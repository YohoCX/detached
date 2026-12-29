//! What listens on a port of another machine is opened from here.

use std::net::TcpListener;

use detached_core::git::testutil::Sandbox;
use detached_core::processes::{self, Definition};
use detached_core::testutil::fake_pg;
use detached_remote::Link;

use crate::common::{self, echo_round_trip};
use crate::hand::{Person, Place, pressable};

/// A machine with a line whose ports come through a real link.
fn at_a_machine(seed: impl FnOnce(&Sandbox)) -> (Person, [Link; 2]) {
    let mut me = Person::at(Place::OtherMachine, seed);
    let (host, client, addr) = common::loopback_links(&me.cx);
    let through = client.clone();
    (me.cx).update(|_, cx| _ = common::install_loopback_forwarder(through, addr, cx));
    (me, [host, client])
}

/// A process called `name` that takes a port.
fn listens(name: &str) -> Definition {
    Definition {
        name: name.into(),
        command: format!("'{}' listen", fake_pg().display()),
        ready: Some("^listening".into()),
        ..Default::default()
    }
}

fn opened(me: &mut Person) -> String {
    let cx = me.cx.clone();
    me.comes_to("nothing was opened", |_| cx.opened_url().is_some());
    cx.opened_url().unwrap()
}

fn port_of(url: &str) -> u16 {
    url.trim_end_matches('/')
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn a_program_of_a_machine_is_opened_through_a_port_here() {
    let (me, _links) = &mut at_a_machine(|sb| {
        processes::save(&sb.state, &common::pushed(sb, "api"), &listens("web")).unwrap();
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Processes");
    me.press("Start");
    me.sees("web is listening on :");
    assert_eq!(me.cx.opened_url(), None);
    me.press("Forward and open");
    let url = opened(me);
    assert_eq!(echo_round_trip(port_of(&url), "hello"), "hello");
    me.press("⇄ 1");
    me.press("Another local port…");
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let other = free.local_addr().unwrap().port();
    drop(free);
    me.press_field("Port on this computer");
    me.key("secondary-a");
    me.types(&other.to_string());
    me.press("Forward");
    me.sees(&format!("localhost:{other} →"));
    me.sees("Forwarded");
    assert_eq!(echo_round_trip(other, "moved"), "moved");
    me.loses_the_line();
    me.waits(15);
    me.sees("Ports show once Home is connected.");
    me.has_the_line_again();
    me.sees("Forwarded");
    assert_eq!(echo_round_trip(other, "again"), "again");
    me.press("Stop");
    me.sees_no("⇄ 1");
    me.comes_to("the port is still held", |_| {
        TcpListener::bind(("127.0.0.1", other)).is_ok()
    });
}

#[test]
fn ports_are_found_and_worked_by_keys() {
    let (me, _links) = &mut at_a_machine(|sb| {
        let api = common::pushed(sb, "api");
        for name in ["web", "docs"] {
            processes::save(&sb.state, &api, &listens(name)).unwrap();
        }
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Processes");
    for name in ["web", "docs"] {
        me.press_by(name, "Start");
        me.sees(&format!("{name} is listening on :"));
    }
    me.key("secondary-shift-space");
    me.key("p");
    me.sees(", web");
    me.sees(", docs");
    me.press_field("Filter the ports");
    me.types("web");
    me.sees_no(", docs");
    me.key("enter");
    me.key("enter");
    me.sees("Forwarded");
    me.key("e");
    me.sees("Port on this computer");
    me.key("escape");
    me.key("x");
    me.sees_no("Forwarded");
}

#[test]
fn links_of_a_machine_lead_to_it() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let (me, _links) = &mut at_a_machine(|sb| {
        sb.commit(
            &common::pushed(sb, "api"),
            "NOTES.md",
            "The notes\n",
            "Notes",
        );
    });
    me.key("secondary-n");
    me.types(&format!(
        "Links\nfake: say [The page](http://localhost:{port}/login);say [The file](NOTES.md)"
    ));
    me.key("enter");
    me.press_words("The page");
    let url = opened(me);
    assert!(url.ends_with("/login"), "{url}");
    assert_ne!(port_of(url.trim_end_matches("/login")), port);
    me.press_words("The file");
    me.sees("The notes");
    me.loses_the_line();
    me.waits(15);
    me.press_words("The page");
    me.sees("Home is not connected, so");
}

#[test]
fn the_port_of_a_process_is_opened_from_its_row() {
    let (me, _links) = &mut at_a_machine(|sb| {
        let api = common::pushed(sb, "api");
        processes::save(&sb.state, &api, &listens("web")).unwrap();
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Processes");
    me.press_by("web", "Start");
    let port = me.until("no port on the row", |look| {
        let mut named = look.things.iter().filter(|e| e.visible() && pressable(e));
        named.find_map(|e| look.words(e).strip_prefix(':')?.parse::<u16>().ok())
    });
    me.press(&format!(":{port}"));
    me.sees("⇄ 1");
    let url = opened(me);
    assert_eq!(echo_round_trip(port_of(&url), "from row"), "from row");
}

#[test]
fn forwarded_ports_stay_visible_and_stoppable_while_a_machine_is_away() {
    let (me, _links) = &mut at_a_machine(|sb| {
        let api = common::pushed(sb, "api");
        for name in ["web", "docs"] {
            processes::save(&sb.state, &api, &listens(name)).unwrap();
        }
    });
    me.goes_to("Repositories");
    me.press("api");
    me.press_tab("Processes");
    for name in ["web", "docs"] {
        me.press_by(name, "Start");
        me.sees(&format!("{name} is listening on :"));
    }
    me.key("secondary-shift-space");
    me.key("p");
    me.sees(", web");
    me.sees(", docs");
    me.press_field("Filter the ports");
    me.types("web");
    me.sees_no(", docs");
    me.key("enter");
    me.key("enter");
    me.sees("Forwarded");
    me.press_field("Filter the ports");
    me.key("secondary-a");
    me.key("backspace");
    me.key("enter");
    me.sees(", docs");
    me.loses_the_line();
    me.waits(15);
    me.sees("Ports show once Home is connected.");
    let look = me.stands_still();
    assert!(look.says("localhost:"), "{}", look.describe());
    assert_eq!(look.buttons("Stop"), 1, "{}", look.describe());
    assert!(!look.says(", docs"), "{}", look.describe());
    me.key("x");
    me.sees_no("localhost:");
    me.sees_no("⇄ 1");
    me.sees("Ports show once Home is connected.");
}

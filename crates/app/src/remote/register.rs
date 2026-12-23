use gpui_kit::App;
use kernel::remote::LinkState;
use kernel::workspace::Workspace;
use kit::basis::Icon;
use kit::controls::item;

use super::{active_host, machines, network, ports};

pub(super) fn register(cx: &mut App) -> Vec<crate::actions::Registration> {
    let _ = ports::Forwards::global(cx);
    machines::register(cx);
    crate::settings::register_page_after(cx, "accounts", "remote", "Network", network::page);
    crate::window::foot(cx, crate::window::Foot::Machine, 0, ports::pill);
    crate::terminal::api::register_remote_host(cx, |cx| {
        active_host(cx).map(|h| (h.name, h.state == LinkState::Online))
    });
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "ports",
            since: "0.9.1",
            welcome: false,
            order: 10,
            title: "Port forwarding",
            steps: vec![crate::tour::Step {
                target: "ports",
                title: "Port forwarding",
                body: "Inspect listening ports on this machine or a paired host, and forward host loopback ports locally.",
                chord: Some(crate::tour::Chord::Action("ports.open")),
                prepare: Some(|window, cx| {
                    crate::settings::close(cx);
                    let machine = Workspace::get(cx).scope().id().machine.clone();
                    ports::open_for(machine, window, cx);
                }),
            }],
        },
    );
    crate::dock::register_new_tab(cx, "ports", 40, |menu, target, cx| {
        let ports = item("ports", "Ports").icon(Icon::Server);
        let keys = crate::keymap::chord_for("ports.open", cx);
        menu.item(ports.keys(keys).on_click(move |w, cx| {
            target.focus(w, cx);
            crate::actions::dispatch(w, cx, "ports.open");
        }))
    });
    vec![crate::actions::register(
        cx,
        "ports.open",
        "Ports",
        crate::actions::Group::View,
        ports::toggle_active,
    )]
}

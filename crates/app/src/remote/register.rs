use gpui_kit::App;
use kernel::remote::LinkState;
use kit::basis::Icon;
use kit::controls::item;

use super::{active_host, machines, network, ports};

pub(super) fn register(cx: &mut App) -> Vec<crate::actions::Registration> {
    let _ = ports::Forwards::global(cx);
    crate::util::register_forwarded(cx, ports::open_own);
    machines::register(cx);
    ports::register(cx);
    crate::settings::register_page_after(cx, "accounts", "remote", "Network", network::page);
    crate::window::foot(cx, crate::window::Foot::Machine, 0, ports::pill);
    crate::terminal::api::register_remote_host(cx, |cx| {
        active_host(cx).map(|h| (h.name, h.state == LinkState::Online))
    });
    crate::dock::register_new_tab(cx, "ports", 40, |menu, target, cx| {
        let ports = item("ports", "Ports").icon(Icon::Share);
        let keys = crate::keymap::keys_for("ports.open", cx);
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
        ports::open,
    )]
}

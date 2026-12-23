use gpui_kit::App;
use kernel::remote::LinkState;

use super::{active_host, machines, network, ports};

pub(super) fn register(cx: &mut App) -> Vec<crate::actions::Registration> {
    let _ = ports::Forwards::global(cx);
    machines::register(cx);
    crate::settings::register_page_after(cx, "accounts", "remote", "Network", network::page);
    crate::window::foot(cx, crate::window::Foot::Machine, 0, ports::pill);
    crate::terminal::api::register_remote_host(cx, |cx| {
        active_host(cx).map(|h| (h.name, h.state == LinkState::Online))
    });
    vec![crate::actions::register(
        cx,
        "ports.open",
        "Ports",
        crate::actions::Group::View,
        ports::toggle_active,
    )]
}

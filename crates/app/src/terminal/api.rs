//! Cross-vertical hooks owned by `terminal`.

use gpui_kit::{App, Global};

pub(crate) type RemoteHostFn = fn(&App) -> Option<(String, bool)>;

#[derive(Default)]
struct Hooks {
    remote_host: Option<RemoteHostFn>,
}

impl Global for Hooks {}

pub(crate) fn register_remote_host(cx: &mut App, host: RemoteHostFn) {
    cx.default_global::<Hooks>().remote_host = Some(host);
}

pub(super) fn remote_host(cx: &App) -> Option<(String, bool)> {
    cx.try_global::<Hooks>()?.remote_host?(cx)
}

#[cfg(test)]
pub(crate) fn has_remote_host(cx: &App) -> bool {
    cx.try_global::<Hooks>()
        .is_some_and(|h| h.remote_host.is_some())
}

//! What other verticals call on `search`.

use gpui_kit::{App, Window};
use kernel::workspace::Workspace;

use super::{Mode, Search};

pub(crate) fn session_chats(id: &str, cx: &mut App) {
    let scope = Workspace::get(cx).scope().id().clone();
    let s = cx.global_mut::<Search>();
    s.mode = Some(Mode::Session);
    s.chat_session = Some((scope, id.into()));
    s.checkout = None;
}

pub(crate) fn choose_checkout(
    title: &'static str,
    run: impl FnOnce(String, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    choose_checkout_in(title, false, run, window, cx);
}

pub(crate) fn choose_writable_checkout(
    title: &'static str,
    run: impl FnOnce(String, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    choose_checkout_in(title, true, run, window, cx);
}

pub(crate) fn choose_checkout_in(
    title: &'static str,
    writable: bool,
    run: impl FnOnce(String, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let w = Workspace::get(cx);
    let repos: Vec<_> = w
        .session_repos()
        .iter()
        .filter(|r| !writable || !r.read_only)
        .collect();
    match repos.as_slice() {
        [] => return,
        [repo] => return run(repo.path.clone(), window, cx),
        _ => {}
    }
    let owner = (w.id().map(str::to_owned), w.session_id().to_owned());
    let s = cx.global_mut::<Search>();
    s.mode = Some(Mode::Checkout(title, writable));
    s.checkout = Some(Box::new(move |repo, window, cx| {
        let w = Workspace::get(cx);
        if w.id() == owner.0.as_deref()
            && w.session_id() == owner.1
            && w.session_repos()
                .iter()
                .any(|r| r.path == repo && (!writable || !r.read_only))
        {
            run(repo, window, cx);
        }
    }));
}

pub(crate) fn overlay_open(cx: &App) -> bool {
    cx.try_global::<Search>()
        .is_some_and(|s| s.mode.is_some() || s.find)
}

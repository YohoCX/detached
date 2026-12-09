//! What features call to add a Settings page and to open Settings at one.

use gpui_kit::{AnyView, App, Window};

use super::{Close, GlobalOpener, Open, OpenTarget, Page, Pages};

/// Where a page is listed, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    App,
    Modules,
    Repo,
}

impl Group {
    pub(super) fn title(self) -> &'static str {
        match self {
            Group::App => "App",
            Group::Modules => "Modules",
            Group::Repo => "Current repository",
        }
    }
}

pub type View = fn(&mut Window, &mut App) -> AnyView;

/// Adds a page, made each time Settings opens; a group lists its pages in the order they came.
pub fn register_page(
    cx: &mut App,
    id: &'static str,
    title: &'static str,
    group: Group,
    view: View,
) {
    let page = Page {
        id,
        title,
        group,
        view,
    };
    cx.default_global::<Pages>().0.push(page);
}

pub fn register_page_after(
    cx: &mut App,
    after: &'static str,
    id: &'static str,
    title: &'static str,
    view: View,
) {
    let pages = &mut cx.default_global::<Pages>().0;
    let (at, group) = pages
        .iter()
        .position(|p| p.id == after)
        .map_or((pages.len(), Group::App), |at| (at + 1, pages[at].group));
    pages.insert(
        at,
        Page {
            id,
            title,
            group,
            view,
        },
    );
}

/// Opens Settings at page `id`, or shows that page when it is open.
pub fn open(cx: &mut App, id: &'static str) {
    let window = crate::shell::main_window(cx).map(|w| w.window_id());
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        o.0.clone()
            .update(cx, |_, cx| cx.emit(Open(id, window, None)));
    }
}

pub(crate) fn open_agent(
    scope: kernel::calls::Scope,
    provider: &'static str,
    window: &Window,
    cx: &mut App,
) {
    let window = window.window_handle().window_id();
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        o.0.clone().update(cx, |_, cx| {
            cx.emit(Open(
                "agents",
                Some(window),
                Some(OpenTarget::Agent { scope, provider }),
            ));
        });
    }
}

pub(super) fn open_shared_skill(name: String, scope: detached_core::store::Scope, cx: &mut App) {
    let window = crate::shell::main_window(cx).map(|w| w.window_id());
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        let item = super::sharing::ItemFocus { name, scope };
        o.0.clone().update(cx, |_, cx| {
            cx.emit(Open("sharing", window, Some(OpenTarget::SharedSkill(item))));
        });
    }
}

/// Closes Settings, as for a page that hands over to a terminal.
pub fn close(cx: &mut App) {
    let window = crate::shell::main_window(cx).map(|w| w.window_id());
    if let Some(o) = cx.try_global::<GlobalOpener>() {
        o.0.clone().update(cx, |_, cx| cx.emit(Close(window)));
    }
}

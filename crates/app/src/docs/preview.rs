//! The "Create index" preview sheet, hosted in the window's overlay slot.

use std::collections::HashMap;

use detached_core::adapters::Provider;
use gpui_kit::{
    AnyView, App, AppContext, ClickEvent, Context, Empty, Global, IntoElement, ParentElement,
    Render, WeakEntity, Window, WindowId,
};
use kernel::calls::ScopeId;
use kernel::workspace::Workspace;
use kit::basis::small;
use kit::controls::button;
use kit::patterns::sheet;

#[derive(Clone)]
struct Request {
    scope: ScopeId,
    repo: String,
    provider: &'static Provider,
}

#[derive(Default)]
struct Hosts(HashMap<WindowId, WeakEntity<PreviewOverlay>>);

impl Global for Hosts {}

struct PreviewOverlay {
    request: Option<Request>,
}

impl PreviewOverlay {
    fn close(&mut self, cx: &mut Context<Self>) {
        self.request = None;
        cx.notify();
    }
}

pub(super) fn overlay(window: &mut Window, cx: &mut App) -> AnyView {
    let view = cx.new(|_| PreviewOverlay { request: None });
    let hosts = &mut cx.default_global::<Hosts>().0;
    hosts.retain(|_, v| v.upgrade().is_some());
    hosts.insert(window.window_handle().window_id(), view.downgrade());
    view.into()
}

pub(super) fn open(
    scope: ScopeId,
    repo: String,
    provider: &'static Provider,
    window: &Window,
    cx: &mut App,
) {
    let id = window.window_handle().window_id();
    if let Some(view) = cx
        .try_global::<Hosts>()
        .and_then(|h| h.0.get(&id))
        .and_then(WeakEntity::upgrade)
    {
        view.update(cx, |v, cx| {
            v.request = Some(Request {
                scope,
                repo,
                provider,
            });
            cx.notify();
        });
    }
}

impl Render for PreviewOverlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(req) = self.request.clone() else {
            return Empty.into_any_element();
        };
        let title = format!("Create index with {}", req.provider.name);
        let this = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut App| {
            this.update(cx, PreviewOverlay::close).ok();
        };
        let cancel = cx.listener(|v, _: &ClickEvent, _, cx| v.close(cx));
        let send = cx.listener(move |v, _: &ClickEvent, _, cx| {
            v.close(cx);
            let w = Workspace::get(cx);
            let ok = w.scope().id() == &req.scope
                && w.scope().is_connected()
                && kernel::chat::default_provider_in(&req.scope, cx).map(|p| p.id)
                    == Some(req.provider.id);
            if !ok {
                let msg = "The provider or workspace changed. Open Create index again.";
                return kernel::activity::say(msg, true, cx);
            }
            crate::chat::ask(req.repo.clone(), kernel::docs::WRITE_INDEX.into(), cx);
        });
        sheet("docs.index-preview", title, close)
            .child(
                small("Send task creates a new chat and immediately sends this message.")
                    .dim()
                    .wraps(),
            )
            .child(super::task_box(kernel::docs::WRITE_INDEX, cx))
            .act(
                button("docs.index-preview.cancel", "Cancel")
                    .quiet()
                    .on_click(cancel),
            )
            .act(
                button("docs.index-preview.send", "Send task")
                    .main()
                    .on_click(send),
            )
            .into_any_element()
    }
}

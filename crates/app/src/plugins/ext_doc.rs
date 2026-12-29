//! Read-only markdown tab for an external document fetched from a `[docs]` plugin.

use detached_core::ext_docs::ExternalDoc;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
};
use kernel::calls::{Scope, ScopeId};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row, small};
use kit::controls::{button, icon_button, tip};
use kit::markdown::{Markdown, Options, is_web};
use kit::patterns::{banner, empty};
use kit::tokens::{ICON_SMALL, height, space};

use crate::actions::{self, Registration};
use crate::dock::DocKind;

fn same_doc(a: &Doc, b: &Doc) -> bool {
    match (a, b) {
        (
            Doc::ExternalDoc {
                workspace: w1,
                provider: p1,
                id: i1,
                ..
            },
            Doc::ExternalDoc {
                workspace: w2,
                provider: p2,
                id: i2,
                ..
            },
        ) => (w1, p1, i1) == (w2, p2, i2),
        _ => a == b,
    }
}

pub(super) struct Docs;

impl DocKind for Docs {
    fn same(&self, a: &Doc, b: &Doc) -> bool {
        same_doc(a, b)
    }

    fn view(&self, doc: &mut Doc, _: bool, window: &mut Window, cx: &mut App) -> AnyView {
        let doc_key = doc.clone();
        let Doc::ExternalDoc {
            workspace,
            provider,
            id,
            title,
        } = doc_key.clone()
        else {
            unreachable!();
        };
        let w = Workspace::get(cx);
        let scope_id = ScopeId {
            machine: w.scope().id().machine.clone(),
            workspace,
        };
        let scope = if scope_id.is_local() {
            Scope::local(scope_id.workspace.clone())
        } else {
            w.scope_in(&scope_id).unwrap_or_else(|| w.scope()).clone()
        };
        cx.new(|cx| View::new(doc_key, scope, provider, id, title, window, cx))
            .into()
    }

    fn id(&self, doc: &Doc) -> SharedString {
        let Doc::ExternalDoc { provider, id, .. } = doc else {
            unreachable!();
        };
        format!("doc.ext_doc.{provider}.{id}").into()
    }

    fn title(&self, doc: &Doc, view: Option<&AnyView>, cx: &App) -> SharedString {
        let Doc::ExternalDoc { id, title, .. } = doc else {
            unreachable!();
        };
        if let Some(view) = view.and_then(|v| v.clone().downcast::<View>().ok())
            && let Some(loaded) = &view.read(cx).doc
            && !loaded.title.is_empty()
        {
            return loaded.title.clone().into();
        }
        if !title.is_empty() {
            title.clone().into()
        } else {
            id.clone().into()
        }
    }

    fn activated(&self, view: &AnyView, _: &mut Window, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<View>() {
            actions::raise(&v.read(cx)._actions, cx);
        }
    }

    fn removed(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Ok(view) = view.clone().downcast::<View>() {
            window.defer(cx, move |_, cx| {
                view.update(cx, |v, _| v._actions.clear());
            });
        }
    }
}

enum State {
    Loading,
    Loaded(Entity<Markdown>),
    Error(String),
}

struct View {
    doc_key: Doc,
    scope: Scope,
    id: String,
    fallback_title: String,
    provider: String,
    doc: Option<ExternalDoc>,
    state: State,
    _load: Task<()>,
    _actions: Vec<Registration>,
}

impl View {
    fn active(&self, cx: &App) -> bool {
        let w = Workspace::get(cx);
        w.scope().id() == self.scope.id() && w.shown().is_some_and(|d| same_doc(d, &self.doc_key))
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state = State::Loading;
        let fetch = self
            .scope
            .get_ext_doc(cx, self.provider.clone(), self.id.clone());
        self._load = cx.spawn_in(window, async move |this, cx| {
            let result = fetch.await;
            let _ = this.update(cx, |v, cx| {
                match result {
                    Ok(doc) => {
                        let opts = Options {
                            page: true,
                            escape_html: true,
                            ..Options::default()
                        };
                        let md = cx.new(|cx| Markdown::new(doc.markdown.clone(), opts, cx));
                        v.doc = Some(doc);
                        v.state = State::Loaded(md);
                    }
                    Err(e) => {
                        v.state = State::Error(e.to_string());
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn new(
        doc_key: Doc,
        scope: Scope,
        provider: String,
        id: String,
        fallback_title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let enabled = cx.weak_entity();
        let attach = actions::register_when(
            cx,
            "extDoc.attach",
            move |cx| {
                enabled.upgrade().is_some_and(|v| {
                    let v = v.read(cx);
                    v.doc.is_some() && v.active(cx)
                })
            },
            move |window, cx| {
                let doc = this.upgrade().and_then(|v| {
                    let v = v.read(cx);
                    v.active(cx).then(|| v.doc.clone()).flatten()
                });
                if let Some(doc) = doc {
                    let w = Workspace::get(cx);
                    let (scope, mission) = (w.scope().clone(), w.session_id().to_owned());
                    crate::chat::attach_external_doc(scope, mission, doc, window, cx);
                }
            },
        );
        let mut view = Self {
            doc_key,
            scope,
            id,
            fallback_title,
            provider,
            doc: None,
            state: State::Loading,
            _load: Task::ready(()),
            _actions: vec![attach],
        };
        view.reload(window, cx);
        view
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match &self.doc {
            Some(doc) if !doc.title.is_empty() => doc.title.clone(),
            _ => self.fallback_title.clone(),
        };
        let from = match &self.doc {
            Some(doc) => match doc.collection.as_deref().filter(|c| !c.is_empty()) {
                Some(collection) => format!("{} · {collection}", doc.provider_name),
                None => doc.provider_name.clone(),
            },
            None => self.provider.clone(),
        };
        let words = |id: &'static str, said: &str| {
            let said = SharedString::from(said.to_owned());
            div().id(id).test_support().min_w_0().aria_label(said)
        };
        let named = row()
            .flex_1()
            .child(Icon::Book.size(ICON_SMALL))
            .child(
                words("ext_doc.title", &title)
                    .tooltip(tip(title.clone()))
                    .child(small(title).strong()),
            )
            .child(words("ext_doc.meta", &from).child(small(from).faint()));
        let url = self.doc.as_ref().and_then(|d| d.url.clone());
        let open = url.filter(|u| is_web(u)).map(|url| {
            icon_button("ext_doc.openUrl", Icon::External, "Open in browser")
                .on_click(move |_, _, cx| crate::util::open_link(&url, cx))
        });
        let attach = self.doc.clone().map(|doc| {
            button("ext_doc.attach", "Attach to chat").on_click(move |_, window, cx| {
                let w = Workspace::get(cx);
                let (scope, mission) = (w.scope().clone(), w.session_id().to_owned());
                crate::chat::attach_external_doc(scope, mission, doc.clone(), window, cx);
            })
        });
        let head = row()
            .flex_none()
            .w_full()
            .min_h(height::control())
            .px(space::ROW)
            .child(named)
            .children(open)
            .children(attach);
        let body = match &self.state {
            State::Loading => empty("Reading the document…")
                .id("ext_doc.loading")
                .into_any_element(),
            State::Loaded(text) => column()
                .id("ext_doc.body")
                .test_support()
                .size_full()
                .child(text.clone())
                .into_any_element(),
            State::Error(error) => banner("ext_doc.error", error.clone())
                .tone(Tone::Bad)
                .button(
                    button("ext_doc.retry", "Try again")
                        .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                )
                .into_any_element(),
        };
        column()
            .size_full()
            .child(head)
            .child(column().flex_1().min_h_0().child(body))
    }
}

//! Read-only markdown tab for an external document fetched from a `[docs]` plugin.

use std::rc::Rc;

use detached_core::ext_docs::ExternalDoc;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Task, Window,
    div,
};
use kernel::calls::{Scope, ScopeId};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use render::{Markdown, MarkdownMode, MarkdownOptions, is_web};
use ui::key_hints::HintClick;
use ui::{self, Icon, space, text, theme};

use crate::actions::{self, Group, Registration};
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
    fn category(&self, _: &Doc) -> &'static str {
        "docs"
    }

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
    scope_id: ScopeId,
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
        w.scope().id() == &self.scope_id && w.shown().is_some_and(|d| same_doc(d, &self.doc_key))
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
        let scope_id = scope.id().clone();
        let fetch = scope.get_ext_doc(cx, provider.clone(), id);
        let load = cx.spawn_in(window, async move |this, cx| {
            let result = fetch.await;
            let _ = this.update(cx, |v, cx| {
                match result {
                    Ok(doc) => {
                        let opts = MarkdownOptions {
                            mode: MarkdownMode::File,
                            breaks: false,
                            escape_html: true,
                            resolve_url: None,
                            allow_image: None,
                            load_image: None,
                            on_link: Some(Rc::new(|url: &str, _, cx: &mut App| {
                                if is_web(url) {
                                    cx.open_url(url);
                                }
                            })),
                            on_link_menu: None,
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
        let this = cx.weak_entity();
        let enabled = cx.weak_entity();
        let attach = actions::register_when(
            cx,
            "extDoc.attach",
            "Attach Document to Chat",
            Group::View,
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
                    crate::chat::attach_external_doc(doc, window, cx);
                }
            },
        );
        Self {
            doc_key,
            scope_id,
            fallback_title,
            provider,
            doc: None,
            state: State::Loading,
            _load: load,
            _actions: vec![attach],
        }
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let title = self
            .doc
            .as_ref()
            .filter(|d| !d.title.is_empty())
            .map_or(self.fallback_title.as_str(), |d| d.title.as_str())
            .to_owned();
        let meta = match &self.doc {
            Some(doc) => match doc.collection.as_deref().filter(|c| !c.is_empty()) {
                Some(col) => format!("{} · {col}", doc.provider_name),
                None => doc.provider_name.clone(),
            },
            None => self.provider.clone(),
        };
        let attach = self.doc.clone().map(|doc| {
            ui::button("ext_doc.attach", "Attach to chat", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Attach to chat")
                .tab_index(0)
                .on_hint_click(move |_, window, cx| {
                    crate::chat::attach_external_doc(doc.clone(), window, cx);
                })
        });
        let open_url = self
            .doc
            .as_ref()
            .and_then(|d| d.url.as_ref())
            .filter(|u| is_web(u))
            .cloned()
            .map(|url| {
                ui::titled(
                    ui::icon_button(
                        "ext_doc.openUrl",
                        Icon::External.size(theme::control::SMALL_ICON),
                        cx,
                    ),
                    "Open in browser",
                )
                .test_support()
                .on_hint_click(move |_, _, cx| cx.open_url(&url))
            });
        let header = ui::band(
            div()
                .flex()
                .items_center()
                .gap(space::MD)
                .px(space::LG)
                .py(space::SM)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .text_color(t.muted)
                        .child(Icon::Book.size(theme::control::SMALL_ICON)),
                )
                .child(
                    div()
                        .id("ext_doc.title")
                        .test_support()
                        .aria_label(title.clone())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .id("ext_doc.meta")
                        .test_support()
                        .aria_label(meta.clone())
                        .flex_none()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(meta),
                )
                .children(open_url)
                .children(attach),
            cx,
        );
        let body = match &self.state {
            State::Loading => ui::loading(cx).id("ext_doc.loading").into_any_element(),
            State::Loaded(md) => div()
                .id("ext_doc.body")
                .test_support()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(md.clone())
                .into_any_element(),
            State::Error(msg) => ui::placeholder(msg.clone(), cx)
                .id("ext_doc.error")
                .test_support()
                .aria_label(msg.clone())
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(div().flex().flex_col().flex_1().min_h_0().child(body))
    }
}

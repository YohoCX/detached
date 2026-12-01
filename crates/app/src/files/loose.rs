//! A file outside the workspace's repos.

use std::path::PathBuf;
use std::sync::Arc;

use detached_core::api;
use detached_core::drafts::{self, Draft};
use detached_core::types::Content;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, AnyWindowHandle, App, AppContext, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, RenderImage, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, prelude::FluentBuilder,
};

use super::api::{Links, Markdown};
use super::code::Code;
use super::content::{self, Loaded};
use super::diff::describe;
use super::markdown::is_markdown;
use super::viewer;
use crate::actions::{self, Group, Registration};
use crate::dock::DocKind;
use crate::ui;
use crate::ui::key_hints::HintClick;
use crate::util::folder_name;
use kernel::blocking;
use kernel::doc::Doc;
use kernel::ui_state;

enum Body {
    Loading,
    Text,
    Image(Arc<RenderImage>),
    Placeholder(SharedString),
}

pub(super) struct Loose {
    path: String,
    code: Entity<Code>,
    body: Body,
    preview: Option<Entity<Markdown>>,
    repo: Option<PathBuf>,
    _load: Task<()>,
    _actions: Vec<Registration>,
    _activated: Subscription,
}

impl Loose {
    fn new(path: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let handle = window.window_handle();
        let this = cx.weak_entity();
        let save = move |_: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| v.save(cx).detach()).ok();
        };
        let this = cx.weak_entity();
        let preview = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| {
                if v.is_markdown() {
                    v.toggle(v.preview.is_none(), window, cx);
                }
            })
            .ok();
        };
        let mut view = Loose {
            code: cx.new(|cx| Code::new(window, cx)),
            path,
            body: Body::Loading,
            preview: None,
            repo: None,
            _load: Task::ready(()),
            _actions: vec![
                actions::register(cx, "file.save", "Save", Group::View, save),
                actions::register(
                    cx,
                    "markdown.preview",
                    "Toggle Markdown Preview",
                    Group::View,
                    preview,
                ),
            ],
            _activated: kernel::invalidate::on_activated(cx, move |v, cx| v.load(handle, cx)),
        };
        view.load(handle, cx);
        view
    }

    fn load(&mut self, window: AnyWindowHandle, cx: &mut Context<Self>) {
        let core = kernel::core(cx).clone();
        let file = PathBuf::from(&self.path);
        let renderer = cx.svg_renderer();
        let read = blocking::run(cx, move || {
            let draft = drafts::load(&core.data_dir, &file);
            let content = Loaded::read(
                &file,
                renderer,
                draft.is_none().then_some(|| api::read_loose_image(&file)),
                || api::read_loose(&file),
            );
            (content, api::repo_root(&core, &file), draft)
        });
        self._load = cx.spawn(async move |this, cx| {
            let (content, repo, draft) = read.await;
            let show = |window: &mut Window, cx: &mut App| {
                this.update(cx, |v, cx| v.loaded(content, repo, draft, window, cx))
                    .ok();
            };
            window.update(cx, |_, window, cx| show(window, cx)).ok();
        });
    }

    fn loaded(
        &mut self,
        content: Result<Loaded, String>,
        repo: Option<PathBuf>,
        draft: Option<Draft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.repo = repo;
        let first = matches!(self.body, Body::Loading);
        let focus = first && crate::dock::can_focus_doc_view(cx.entity_id(), window, cx);
        let text = match content {
            Ok(Loaded::File(Content::Text { text })) => Some(text),
            _ if self.code.read(cx).unsaved() => return,
            Ok(Loaded::File(Content::Missing)) | Err(_) if draft.is_some() => None,
            Ok(Loaded::Image(image)) => return self.show_body(Body::Image(image), cx),
            Ok(Loaded::File(c)) => {
                return self.show_body(Body::Placeholder(describe(&c).into()), cx);
            }
            Err(e) => return self.show_body(Body::Placeholder(e.into()), cx),
        };
        let previous = self.preview.as_ref().map(|_| self.code.read(cx).text(cx));
        let file = PathBuf::from(&self.path);
        self.code.update(cx, |c, cx| {
            c.set_editable(true, cx);
            c.set_file(Some(file));
            if let Some(draft) = draft.filter(|_| !c.unsaved()) {
                c.set_draft(&self.path, text.as_deref(), draft, window, cx);
            } else if let Some(text) = &text {
                c.set(&self.path, text, true, window, cx);
            }
        });
        self.body = Body::Text;
        if let (Some(preview), Some(previous)) = (&self.preview, previous) {
            let text = self.code.read(cx).text(cx);
            if text != previous {
                preview.update(cx, |m, cx| m.set_text(text.into(), cx));
            }
        } else if first {
            let on = self.is_markdown()
                && !self.code.read(cx).unsaved()
                && ui_state::get("viewer.mdPreview", cx).unwrap_or(true);
            self.set_preview(on, focus, window, cx);
        }
        cx.notify();
    }

    fn show_body(&mut self, body: Body, cx: &mut Context<Self>) {
        self.body = body;
        self.preview = None;
        cx.notify();
    }

    fn is_markdown(&self) -> bool {
        matches!(self.body, Body::Text) && is_markdown(&self.path)
    }

    fn toggle(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        ui_state::set("viewer.mdPreview", on, cx);
        self.set_preview(on, true, window, cx);
        cx.notify();
    }

    fn set_preview(&mut self, on: bool, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        if on {
            let preview = self.preview.get_or_insert_with(|| {
                let links = Links::Loose {
                    path: PathBuf::from(&self.path),
                };
                let text = self.code.read(cx).text(cx);
                cx.new(|cx| Markdown::new(text, links, false, cx))
            });
            if focus {
                preview.update(cx, |m, cx| m.focus(window, cx));
            }
        } else {
            self.preview = None;
            if focus {
                self.code.update(cx, |c, cx| c.focus(window, cx));
            }
        }
    }

    fn draft(&self, cx: &App) -> Option<(PathBuf, Draft)> {
        let draft = self.code.read(cx).draft(cx)?;
        Some((PathBuf::from(&self.path), draft))
    }

    fn discard(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.code.update(cx, |c, cx| c.discard(cx))
    }

    fn save(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        let file = PathBuf::from(&self.path);
        self.code.update(cx, |c, cx| c.save(file, cx))
    }
}

impl Render for Loose {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match (&self.body, &self.preview) {
            (Body::Loading, _) => ui::loading(cx).id("file.loading").into_any_element(),
            (Body::Text, Some(preview)) => preview.clone().into_any_element(),
            (Body::Text, None) => self.code.clone().into_any_element(),
            (Body::Image(image), _) => content::image(image, &self.path, cx).into_any_element(),
            (Body::Placeholder(msg), _) => ui::placeholder(msg.clone(), cx)
                .id("file.placeholder")
                .test_support()
                .aria_label(msg.clone())
                .into_any_element(),
        };
        let add = self.repo.as_ref().map(|root| {
            let name = folder_name(&root.to_string_lossy()).to_string();
            let root = root.to_string_lossy().into_owned();
            let path = PathBuf::from(&self.path);
            ui::button("loose.add", format!("Add {name} to the workspace"), cx)
                .test_support()
                .on_hint_click(move |_, _, cx| {
                    let (path, added) = (path.clone(), crate::repos::add_folder(root.clone(), cx));
                    cx.spawn(async move |cx| {
                        added.await;
                        cx.update(|cx| super::open_paths(cx, vec![path]));
                    })
                    .detach();
                })
        });
        let shown = self.path.replace('\\', "/");
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                viewer::header(&shown, "Outside the workspace", cx)
                    .child(div().flex_1())
                    .when(self.is_markdown(), |h| {
                        let this = cx.weak_entity();
                        h.child(viewer::markdown_toggle(
                            self.preview.is_some(),
                            move |on, w, cx| {
                                this.update(cx, |v, cx| v.toggle(on, w, cx)).ok();
                            },
                            cx,
                        ))
                    })
                    .children(add),
            )
            .child(div().flex().flex_col().flex_1().min_h_0().child(body))
    }
}

pub struct LooseDocs;

impl DocKind for LooseDocs {
    fn category(&self, doc: &Doc) -> &'static str {
        match doc {
            Doc::Loose(p) if is_markdown(p) => "docs",
            _ => "code",
        }
    }

    fn view(&self, doc: &mut Doc, _: bool, window: &mut Window, cx: &mut App) -> AnyView {
        let Doc::Loose(path) = doc else {
            unreachable!()
        };
        let path = path.clone();
        cx.new(|cx| Loose::new(path, window, cx)).into()
    }

    fn activated(&self, view: &AnyView, _: &mut Window, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<Loose>() {
            actions::raise(&v.read(cx)._actions, cx);
        }
    }

    fn unsaved(&self, view: &AnyView, cx: &App) -> bool {
        let unsaved = |v: Entity<Loose>| v.read(cx).code.read(cx).unsaved();
        view.clone().downcast::<Loose>().is_ok_and(unsaved)
    }

    fn draft(&self, view: &AnyView, cx: &App) -> Option<(PathBuf, Draft)> {
        view.clone().downcast::<Loose>().ok()?.read(cx).draft(cx)
    }

    fn discard(&self, view: &AnyView, cx: &mut App) -> Task<()> {
        match view.clone().downcast::<Loose>() {
            Ok(v) => v.update(cx, |v, cx| v.discard(cx)),
            Err(_) => Task::ready(()),
        }
    }

    fn save(&self, view: &AnyView, _: &mut Window, cx: &mut App) -> Task<bool> {
        match view.clone().downcast::<Loose>() {
            Ok(v) => v.update(cx, |v, cx| v.save(cx)),
            Err(_) => Task::ready(true),
        }
    }

    fn id(&self, doc: &Doc) -> SharedString {
        match doc {
            Doc::Loose(p) => format!("doc.loose.{p}").into(),
            _ => unreachable!(),
        }
    }

    fn title(&self, doc: &Doc, _: Option<&AnyView>, _: &App) -> SharedString {
        match doc {
            Doc::Loose(p) => folder_name(p).to_string().into(),
            _ => unreachable!(),
        }
    }

    fn tip(&self, doc: &Doc, _: &App) -> Option<SharedString> {
        match doc {
            Doc::Loose(p) => Some(p.clone().into()),
            _ => None,
        }
    }
}

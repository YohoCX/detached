//! A file in the working tree or at a ref, or what it is when it is not text.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use detached_core::api;
use detached_core::drafts::{self, Draft};
use detached_core::types::Content;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, EntityId, InteractiveElement, IntoElement, ParentElement,
    Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    Window, div, prelude::FluentBuilder,
};

use super::api::{Links, Markdown};
use super::code::Code;
use super::content::{self, Loaded};
use super::diff::describe;
use super::goto::{Goto, GotoLine};
use super::markdown::is_markdown;
use super::viewer;
use crate::actions::{self, Group, Registration};
use crate::ui;
use kernel::blocking;
use kernel::doc::Location;
use kernel::ui_state;
use kernel::workspace::{Event, Workspace};

enum Body {
    Loading,
    Text { conflicted: bool },
    Image(Arc<RenderImage>),
    Placeholder(SharedString),
}

pub(super) struct FileView {
    viewer: EntityId,
    loc: Location,
    read_only: bool,
    code: Entity<Code>,
    body: Body,
    /// A markdown file's preview, in place of its source.
    preview: Option<Entity<Markdown>>,
    /// Put the cursor on the location's line once loaded.
    reveal: bool,
    restored: Option<crate::dock::ViewPosition>,
    goto: Option<(Entity<GotoLine>, Subscription)>,
    _load: Task<()>,
    _actions: Vec<Registration>,
    _status: Subscription,
}

impl FileView {
    pub fn raise(&self, cx: &App) {
        actions::raise(&self._actions, cx);
    }

    pub(super) fn new(
        viewer: EntityId,
        loc: Location,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let goto = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| v.open_goto(window, cx)).ok();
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
        let this = cx.weak_entity();
        let save = move |_: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| v.save(cx).detach()).ok();
        };
        let actions = vec![
            actions::register(cx, "file.save", "Save", Group::View, save),
            actions::register(cx, "editor.gotoLine", "Go to Line", Group::Navigate, goto),
            actions::register(
                cx,
                "markdown.preview",
                "Toggle Markdown Preview",
                Group::View,
                preview,
            ),
        ];
        let workspace = Workspace::global(cx);
        let status = cx.subscribe_in(&workspace, window, |this: &mut Self, _, e, window, cx| {
            if matches!(e, Event::Status(repo) if *repo == this.loc.repo) {
                this.load(window, cx);
            }
        });
        let mut view = FileView {
            viewer,
            read_only,
            loc,
            code: cx.new(|cx| Code::new(window, cx)),
            body: Body::Loading,
            preview: None,
            reveal: true,
            restored: None,
            goto: None,
            _load: Task::ready(()),
            _actions: actions,
            _status: status,
        };
        view.load(window, cx);
        view
    }

    pub(super) fn unsaved(&self, cx: &App) -> bool {
        self.code.read(cx).unsaved()
    }

    pub(super) fn draft(&self, cx: &App) -> Option<(PathBuf, Draft)> {
        if self.read_only || self.loc.rev.is_some() {
            return None;
        }
        let draft = self.code.read(cx).draft(cx)?;
        Some((Path::new(&self.loc.repo).join(&self.loc.path), draft))
    }

    pub(super) fn discard(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if self.read_only || self.loc.rev.is_some() {
            return Task::ready(());
        }
        self.code.update(cx, |c, cx| c.discard(cx))
    }

    pub(super) fn save(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        let repo = self.loc.repo.clone();
        let file = Path::new(&repo).join(&self.loc.path);
        let saved = self.code.update(cx, |c, cx| c.save(file, cx));
        cx.spawn(async move |_, cx| {
            let ok = saved.await;
            if ok {
                cx.update(|cx| kernel::invalidate::status(cx, &repo).detach());
            }
            ok
        })
    }

    pub(super) fn position(&self, cx: &App) -> Option<crate::dock::ViewPosition> {
        self.restored.or_else(|| {
            (self.preview.is_none() && matches!(self.body, Body::Text { .. }))
                .then(|| self.code.read(cx).position(cx))
        })
    }

    pub(super) fn restore(&mut self, at: crate::dock::ViewPosition) {
        self.restored = Some(at);
    }

    /// A fresh show: loads `loc` and reveals its line.
    pub(super) fn show(&mut self, loc: Location, window: &mut Window, cx: &mut Context<Self>) {
        self.loc = loc;
        self.restored = None;
        self.reveal = true;
        // Until the new text lands, keys would edit the old one.
        self.code.update(cx, |c, cx| {
            c.set_editable(false, cx);
            c.set_file(None);
        });
        self.load(window, cx);
        cx.notify();
    }

    /// Replacing the task drops a read still running, so stale results never land.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let core = kernel::core(cx).clone();
        let l = self.loc.clone();
        let editable = l.rev.is_none() && !self.read_only;
        let renderer = cx.svg_renderer();
        let read = blocking::run(cx, move || {
            let draft = editable
                .then(|| drafts::load(&core.data_dir, &Path::new(&l.repo).join(&l.path)))
                .flatten();
            let rev = l.rev.as_deref();
            let content = Loaded::read(
                Path::new(&l.path),
                renderer,
                draft
                    .is_none()
                    .then_some(|| api::read_image_bytes(&core, &l.repo, rev, &l.path)),
                || api::read_file(&core, &l.repo, rev, &l.path),
            );
            (content, draft)
        });
        self._load = cx.spawn_in(window, async move |this, cx| {
            let (content, draft) = read.await;
            this.update_in(cx, |v, window, cx| v.loaded(content, draft, window, cx))
                .ok();
        });
    }

    fn loaded(
        &mut self,
        content: Result<Loaded, String>,
        draft: Option<Draft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reveal = std::mem::take(&mut self.reveal);
        let editable = self.loc.rev.is_none() && !self.read_only;
        let (text, conflicted) = match content {
            Ok(Loaded::File(Content::Text { text })) => (Some(text), false),
            Ok(Loaded::File(Content::Conflicted { text })) => (Some(text), true),
            _ if self.code.read(cx).unsaved() => return,
            Ok(Loaded::Image(image)) => return self.show_body(Body::Image(image), cx),
            Ok(Loaded::File(Content::Missing)) if editable && draft.is_some() => (None, false),
            Ok(Loaded::File(c)) => return self.placeholder(describe(&c), cx),
            Err(e) => return self.placeholder(e, cx),
        };
        let (path, line) = (&self.loc.path, self.loc.line.unwrap_or(1));
        let shown = reveal && crate::dock::can_focus_doc_view(self.viewer, window, cx);
        let restored = self.restored.take();
        let file = editable.then(|| Path::new(&self.loc.repo).join(&self.loc.path));
        self.code.update(cx, |c, cx| {
            c.set_editable(editable, cx);
            c.set_file(file);
            if let Some(draft) = draft.filter(|_| editable && !c.unsaved()) {
                c.set_draft(path, text.as_deref(), draft, window, cx);
            } else if let Some(text) = &text {
                c.set(path, text, !reveal, window, cx);
            }
            if let Some(at) = restored {
                c.restore(at, cx);
            } else if reveal {
                c.reveal(line, 1, shown, window, cx);
            }
        });
        self.body = Body::Text { conflicted };
        if !self.is_markdown() || reveal {
            self.preview = None;
        }
        if let (Some(p), Some(text)) = (&self.preview, text) {
            p.update(cx, |m, cx| m.set_text(text.into(), cx));
        } else if reveal
            && restored.is_none()
            && !self.code.read(cx).unsaved()
            && self.is_markdown()
            && self.loc.line.is_none()
        {
            let on = ui_state::get("viewer.mdPreview", cx).unwrap_or(true);
            self.set_preview(on, shown, window, cx);
        }
        cx.notify();
    }

    fn is_markdown(&self) -> bool {
        matches!(self.body, Body::Text { conflicted: false }) && is_markdown(&self.loc.path)
    }

    fn toggle(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        ui_state::set("viewer.mdPreview", on, cx);
        self.set_preview(on, true, window, cx);
    }

    fn set_preview(&mut self, on: bool, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !on {
            self.preview = None;
            if focus {
                self.code.update(cx, |c, cx| c.focus(window, cx));
            }
        } else if self.preview.is_none() {
            let l = &self.loc;
            let links = Links::Repo {
                repo: l.repo.clone(),
                rev: l.rev.clone(),
                path: l.path.clone(),
            };
            let text = self.code.read(cx).text(cx);
            let preview = cx.new(|cx| Markdown::new(text, links, false, cx));
            if focus {
                preview.update(cx, |m, cx| m.focus(window, cx));
            }
            self.preview = Some(preview);
        }
        cx.notify();
    }

    fn placeholder(&mut self, text: String, cx: &mut Context<Self>) {
        self.show_body(Body::Placeholder(text.into()), cx);
    }

    fn show_body(&mut self, body: Body, cx: &mut Context<Self>) {
        self.body = body;
        self.goto = None;
        self.preview = None;
        cx.notify();
    }

    fn open_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.body, Body::Text { .. }) {
            return;
        }
        // Go to Line shows the source without changing what a markdown file opens in.
        self.preview = None;
        let goto = cx.new(|cx| GotoLine::new(window, cx));
        let events = cx.subscribe_in(&goto, window, |this: &mut Self, _, e, window, cx| {
            this.goto = None;
            match *e {
                Goto::To(line, col) => {
                    this.code
                        .update(cx, |c, cx| c.reveal(line, col, true, window, cx));
                    let at = Location {
                        line: Some(line),
                        ..this.loc.clone()
                    };
                    kernel::nav::visit(cx, &at);
                }
                Goto::Back => this.code.update(cx, |c, cx| c.focus(window, cx)),
                Goto::Closed => {}
            }
            cx.notify();
        });
        self.goto = Some((goto, events));
        cx.notify();
    }
}

impl Render for FileView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = &self.loc;
        let name = Workspace::get(cx).name_of(&l.repo).to_string();
        let repo = match &l.rev {
            Some(rev) => format!("{name} @ {rev}"),
            None => name,
        };
        let body = match (&self.body, &self.preview) {
            (Body::Loading, _) => ui::loading(cx).id("file.loading").into_any_element(),
            (Body::Text { .. }, Some(preview)) => preview.clone().into_any_element(),
            (Body::Text { .. }, None) => self.code.clone().into_any_element(),
            (Body::Image(image), _) => content::image(image, &l.path, cx).into_any_element(),
            (Body::Placeholder(msg), _) => ui::placeholder(msg.clone(), cx)
                .id("file.placeholder")
                .test_support()
                .aria_label(msg.clone())
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                viewer::header(&l.path, repo, cx)
                    .child(div().flex_1())
                    .when(self.is_markdown(), |h| {
                        let this = cx.weak_entity();
                        h.child(viewer::markdown_toggle(
                            self.preview.is_some(),
                            move |on, window, cx| {
                                this.update(cx, |v, cx| v.toggle(on, window, cx)).ok();
                            },
                            cx,
                        ))
                    }),
            )
            .when(matches!(self.body, Body::Text { conflicted: true }), |d| {
                d.child(viewer::conflict_bar(cx))
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .children(self.goto.as_ref().map(|g| g.0.clone())),
            )
    }
}

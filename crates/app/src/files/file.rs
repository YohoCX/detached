//! A file in the working tree or at a ref, or what it is when it is not text.

use std::path::PathBuf;
use std::sync::Arc;

use detached_core::drafts::Draft;
use detached_core::types::Content;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, EntityId, InteractiveElement, IntoElement, ParentElement,
    Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    Window, div, prelude::FluentBuilder,
};

use super::api::{Links, markdown_options_in};
use super::code::Code;
use super::content::{self, Loaded, TabContent};
use super::diff::describe;
use super::goto::{Goto, GotoLine};
use super::viewer;
use crate::actions::{self, Group, Registration};
use kernel::calls::{FileSource, Scope};
use kernel::doc::Location;
use kernel::resource::Interest;
use kernel::ui_state;
use kernel::workspace::Workspace;
use render::{Markdown, MarkdownMode, is_markdown};
use ui;
use ui::key_hints::HintClick;

enum Body {
    Loading,
    Text { conflicted: bool },
    Image(Arc<RenderImage>),
    Placeholder(SharedString),
}

pub(super) struct FileView {
    viewer: EntityId,
    loc: Location,
    scope: Scope,
    read_only: bool,
    code: Entity<Code>,
    body: Body,
    load_error: Option<String>,
    /// A markdown file's preview, in place of its source.
    preview: Option<Entity<Markdown>>,
    /// Put the cursor on the location's line once loaded.
    reveal: bool,
    restored: Option<crate::dock::ViewPosition>,
    goto: Option<(Entity<GotoLine>, Subscription)>,
    _load: Option<(Interest<TabContent>, Subscription)>,
    _workspace: Subscription,
    _actions: Vec<Registration>,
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
        let markdown_target = cx.weak_entity();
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
        let this = cx.weak_entity();
        let history = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| v.line_history(window, cx)).ok();
        };
        let actions = vec![
            actions::register(cx, "file.save", "Save", Group::View, save),
            actions::register(
                cx,
                "vcs.lineHistory",
                "Show History for Selected Lines",
                Group::Vcs,
                history,
            ),
            actions::register(cx, "editor.gotoLine", "Go to Line", Group::Navigate, goto),
            actions::register_when(
                cx,
                "markdown.preview",
                "Toggle Markdown Preview",
                Group::View,
                move |cx| {
                    markdown_target
                        .upgrade()
                        .is_some_and(|view| view.read(cx).is_markdown())
                },
                preview,
            ),
        ];
        let scope = Workspace::get(cx).scope().clone();
        let _workspace = Workspace::observe(cx, |this: &mut FileView, cx| {
            if matches!(this.body, Body::Text { .. }) {
                let editable = this.editable(cx);
                let file = editable.then(|| (this.scope.clone(), this.source()));
                this.code.update(cx, |c, cx| {
                    c.set_editable(editable, cx);
                    c.set_file(file);
                });
            }
            cx.notify();
        });
        let mut view = FileView {
            viewer,
            read_only,
            loc,
            scope,
            code: cx.new(|cx| Code::new(window, cx)),
            body: Body::Loading,
            load_error: None,
            preview: None,
            reveal: true,
            restored: None,
            goto: None,
            _load: None,
            _workspace,
            _actions: actions,
        };
        view.load(window, cx);
        view
    }

    fn line_history(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview.is_some() || !matches!(self.body, Body::Text { .. }) {
            kernel::activity::say("Open a source file to show line history", false, cx);
            return;
        }
        let revision = self.loc.rev.clone().unwrap_or_else(|| "HEAD".into());
        let lines = self.code.read(cx).line_history(revision, cx);
        crate::history::open_line_history(
            self.loc.repo.clone(),
            self.loc.path.clone(),
            lines,
            window,
            cx,
        );
    }

    fn repo_read_only(&self, cx: &App) -> bool {
        Workspace::get(cx).is_read_only_in(self.scope.id(), &self.loc.repo)
    }

    fn editable(&self, cx: &App) -> bool {
        !self.read_only && !self.repo_read_only(cx) && self.loc.rev.is_none()
    }

    pub(super) fn unsaved(&self, cx: &App) -> bool {
        self.code.read(cx).unsaved()
    }

    pub(super) fn draft(&self, cx: &App) -> Option<(PathBuf, Draft)> {
        if !self.editable(cx) {
            return None;
        }
        let draft = self.code.read(cx).draft(cx)?;
        Some((self.source().draft_path()?, draft))
    }

    pub(super) fn discard(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if !self.editable(cx) {
            return Task::ready(());
        }
        self.code.update(cx, |c, cx| c.discard(cx))
    }

    pub(super) fn save(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        if !self.editable(cx) {
            return Task::ready(true);
        }
        let Some((load, _)) = &self._load else {
            return Task::ready(false);
        };
        let resource = load.resource().clone();
        self.code.update(cx, |c, cx| c.save(resource, cx))
    }

    pub(super) fn input_focus(&self, cx: &App) -> Option<gpui_kit::FocusHandle> {
        (self.editable(cx) && self.preview.is_none() && matches!(self.body, Body::Text { .. }))
            .then(|| self.code.read(cx).input_focus(cx))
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
        let same_file =
            (&self.loc.repo, &self.loc.rev, &self.loc.path) == (&loc.repo, &loc.rev, &loc.path);
        self.loc = loc;
        self.restored = None;
        self.reveal = true;
        if !same_file {
            self.code.update(cx, |c, cx| {
                c.set_editable(false, cx);
                c.set_file(None);
            });
        }
        self.load(window, cx);
        cx.notify();
    }

    fn source(&self) -> FileSource {
        FileSource::Repo {
            repo: self.loc.repo.clone(),
            rev: self.loc.rev.clone(),
            path: self.loc.path.clone(),
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editable = self.editable(cx);
        let resource = content::tab(cx, self.scope.clone(), self.source(), editable);
        let sub = cx.observe_in(&resource, window, |this, r, window, cx| {
            if let Some(value) = this
                .code
                .update(cx, |c, cx| c.tab_value(&r, &this.scope, cx))
            {
                this.loaded(value.content, value.draft, window, cx);
            }
        });
        self._load = Some((Interest::new(resource, cx), sub));
    }

    fn loaded(
        &mut self,
        content: Result<Loaded, String>,
        draft: Option<Draft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editable = self.editable(cx);
        let unsaved = self.code.read(cx).unsaved();
        self.load_error = content.as_ref().err().cloned();
        let (observed, conflicted) = match content {
            Ok(Loaded::File(Content::Text { text })) => (Some(Some(text)), false),
            Ok(Loaded::File(Content::Conflicted { text })) => (Some(Some(text)), true),
            Ok(Loaded::File(Content::Missing)) if unsaved || draft.is_some() => (Some(None), false),
            _ if unsaved => {
                cx.notify();
                return;
            }
            _ if draft.is_some() => (None, false),
            Ok(Loaded::Image(image)) => return self.show_body(Body::Image(image), cx),
            Ok(Loaded::File(Content::Missing)) => {
                return self.placeholder(format!("File not found: {}", self.loc.path), cx);
            }
            Ok(Loaded::File(c)) => return self.placeholder(describe(&c), cx),
            Err(_) => return self.placeholder(format!("Could not read {}", self.loc.path), cx),
        };
        let reveal = std::mem::take(&mut self.reveal);
        let (path, line) = (&self.loc.path, self.loc.line.unwrap_or(1));
        let shown = reveal && crate::dock::can_focus_doc_view(self.viewer, window, cx);
        let restored = self.restored.take();
        let file = editable.then(|| (self.scope.clone(), self.source()));
        let observed = observed.as_ref().map(|text| text.as_deref());
        self.code.update(cx, |c, cx| {
            c.set_editable(editable, cx);
            c.set_file(file);
            if let Some(draft) = draft.filter(|_| editable && reveal && !c.unsaved()) {
                c.set_draft(path, observed, draft, window, cx);
            } else if let Some(text) = observed {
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
        if let Some(p) = &self.preview {
            let text = self.code.read(cx).text(cx);
            p.update(cx, |m, cx| m.set_text(text, cx));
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
            let opts = markdown_options_in(self.scope.clone(), links, MarkdownMode::File, false);
            let preview = cx.new(|cx| Markdown::new(text, opts, cx));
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = &self.loc;
        let resource = self._load.as_ref().map(|(load, _)| load.resource());
        let name = Workspace::get(cx)
            .name_of_in(self.scope.id(), &l.repo)
            .to_string();
        let show_repo = l.rev.is_some() || !viewer::is_single_repo(self.scope.id(), &l.repo, cx);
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
        let read_only_note = self.repo_read_only(cx).then(|| {
            ui::badge("Read only", ui::theme(cx).muted, cx)
                .id("viewer.readOnly")
                .test_support()
                .aria_label("Read only")
                .into_any_element()
        });
        let editable = self.editable(cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                viewer::header(&l.path, repo, show_repo, read_only_note, cx)
                    .children(
                        editable
                            .then(|| {
                                resource.and_then(|r| Code::save_button(&self.code, r, window, cx))
                            })
                            .flatten(),
                    )
                    .when(self.is_markdown(), |h| {
                        let this = cx.weak_entity();
                        h.when(editable, |h| {
                            let (scope, repo, path) =
                                (self.scope.clone(), l.repo.clone(), l.path.clone());
                            h.child(
                                ui::titled(
                                    ui::button("viewer.council", "Council", cx),
                                    "Start Council on this plan",
                                )
                                .test_support()
                                .on_hint_click(
                                    move |_, window, cx| {
                                        super::api::open_plan_council(
                                            scope.clone(),
                                            repo.clone(),
                                            path.clone(),
                                            window,
                                            cx,
                                        );
                                    },
                                ),
                            )
                        })
                        .child(viewer::markdown_toggle(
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
            .children(resource.and_then(|r| Code::conflict_bar(&self.code, r, window, cx)))
            .when_some(
                self.load_error.as_ref().zip(resource),
                |d, (error, resource)| {
                    let resource = resource.clone();
                    d.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(ui::space::SM)
                            .p(ui::space::SM)
                            .text_size(ui::text::small())
                            .text_color(ui::theme(cx).error)
                            .child(error.clone())
                            .child(
                                ui::button("file.retry", "Retry reading file", cx)
                                    .test_support()
                                    .role(gpui_kit::Role::Button)
                                    .tab_index(0)
                                    .on_hint_click(move |_, _, cx| {
                                        resource.update(cx, |r, cx| r.refresh(cx))
                                    }),
                            ),
                    )
                },
            )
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

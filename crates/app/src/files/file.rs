//! A file in the working tree or at a ref, or what it is when it is not text.

use std::path::PathBuf;
use std::sync::Arc;

use detached_core::drafts::Draft;
use detached_core::types::Content;
use gpui_kit::{
    App, AppContext, Context, Entity, EntityId, IntoElement, ParentElement, Render, RenderImage,
    SharedString, Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
};

use super::api::Links;
use super::code::{Code, Done, EditLine};
use super::content::{self, Loaded, TabContent};
use super::goto::{Goto, GotoLine};
use super::{head, reading, viewer};
use crate::actions::{self, Registration};
use kernel::calls::{FileSource, Scope, ScopeId};
use kernel::doc::Location;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::column;
use kit::controls::button;
use kit::markdown::{Markdown, is_markdown};
use kit::patterns::banner;
use kit::tokens::space;

enum Body {
    Loading,
    /// With conflicts, whether one side deleted it. `fixed` says why it cannot be edited.
    Text {
        conflicted: Option<bool>,
        fixed: Option<SharedString>,
    },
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
    since: Option<crate::window::Since>,
    restored: Option<crate::dock::ViewPosition>,
    goto: Option<(Entity<GotoLine>, Subscription)>,
    _load: Option<(Interest<TabContent>, Subscription)>,
    _workspace: Subscription,
    _code: [Subscription; 3],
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
        let scope = Workspace::get(cx).scope().clone();
        let _workspace = Workspace::observe(cx, |this: &mut FileView, cx| {
            // Until the next file is read, the text is that of the last one.
            if matches!(this.body, Body::Text { .. }) && !this.reveal {
                let editable = this.can_edit(cx);
                let held = editable || this.unsaved(cx);
                let file = held.then(|| (this.scope.clone(), this.source()));
                this.code.update(cx, |c, cx| {
                    c.set_editable(editable, cx);
                    c.set_file(file);
                });
            }
            cx.notify();
        });
        let code = cx.new(|cx| Code::new(window, cx).with_history());
        let _code = [
            cx.observe(&code, |_, _, cx| cx.notify()),
            cx.subscribe_in(&code, window, |v, _, _: &Done, window, cx| {
                v.edit(false, window, cx);
            }),
            cx.subscribe_in(
                &code,
                window,
                |v, _, EditLine(line): &EditLine, window, cx| {
                    if v.can_edit(cx) {
                        v.edit(true, window, cx);
                        v.code
                            .update(cx, |c, cx| c.reveal(*line, 1, true, window, cx));
                    }
                },
            ),
        ];
        let mut view = FileView {
            viewer,
            read_only,
            loc,
            scope,
            code,
            body: Body::Loading,
            load_error: None,
            preview: None,
            reveal: true,
            since: None,
            restored: None,
            goto: None,
            _load: None,
            _workspace,
            _code,
            _actions: Self::register(cx),
        };
        view.load(window, cx);
        view
    }

    fn register(cx: &mut Context<Self>) -> Vec<Registration> {
        let goto_target = cx.weak_entity();
        let this = cx.weak_entity();
        let goto = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| v.open_goto(window, cx)).ok();
        };
        let markdown_target = cx.weak_entity();
        let this = cx.weak_entity();
        let preview = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| {
                if v.is_markdown() {
                    v.edit(v.preview.is_some(), window, cx);
                }
            })
            .ok();
        };
        let edit_target = cx.weak_entity();
        let this = cx.weak_entity();
        let edit = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| v.edit(true, window, cx)).ok();
        };
        let save_target = cx.weak_entity();
        let this = cx.weak_entity();
        let save = move |_: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| v.save(cx).detach()).ok();
        };
        let this = cx.weak_entity();
        let history = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| v.line_history(window, cx)).ok();
        };
        let run_check = cx.weak_entity();
        let this = cx.weak_entity();
        let run_mark = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| {
                if v.preview.is_none() && matches!(v.body, Body::Text { .. }) {
                    v.code.update(cx, |c, cx| c.run_here(window, cx));
                }
            })
            .ok();
        };
        vec![
            actions::register_when(
                cx,
                "file.save",
                move |cx| {
                    save_target
                        .upgrade()
                        .is_some_and(|v| v.read(cx).can_edit(cx))
                },
                save,
            ),
            actions::register_when(
                cx,
                "file.edit",
                move |cx| {
                    edit_target
                        .upgrade()
                        .is_some_and(|v| v.read(cx).can_edit(cx))
                },
                edit,
            ),
            actions::register_when(
                cx,
                "file.run",
                move |cx| {
                    run_check.upgrade().is_some_and(|v| {
                        let v = v.read(cx);
                        v.preview.is_none()
                            && matches!(v.body, Body::Text { .. })
                            && v.code.read(cx).has_plugin_marks(cx)
                    })
                },
                run_mark,
            ),
            actions::register(cx, "vcs.lineHistory", history),
            actions::register_when(
                cx,
                "editor.gotoLine",
                move |cx| {
                    goto_target
                        .upgrade()
                        .is_some_and(|v| matches!(v.read(cx).body, Body::Text { .. }))
                },
                goto,
            ),
            actions::register_when(
                cx,
                "markdown.preview",
                move |cx| {
                    markdown_target
                        .upgrade()
                        .is_some_and(|view| view.read(cx).is_markdown())
                },
                preview,
            ),
        ]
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

    /// Whether it is a text that can be changed.
    fn can_edit(&self, cx: &App) -> bool {
        matches!(self.body, Body::Text { fixed: None, .. }) && self.editable(cx)
    }

    pub(super) fn unsaved(&self, cx: &App) -> bool {
        self.code.read(cx).unsaved()
    }

    pub(super) fn runs(&self, cx: &App) -> bool {
        self.code.read(cx).runs(cx)
    }

    pub(super) fn draft(&self, cx: &App) -> Option<(PathBuf, Draft)> {
        let draft = self.code.read(cx).draft(cx)?;
        Some((self.source().draft_path()?, draft))
    }

    pub(super) fn discard(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.code.update(cx, |c, cx| c.discard(cx))
    }

    pub(super) fn save(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        if !self.unsaved(cx) {
            return Task::ready(true);
        }
        if !self.editable(cx) {
            let why = format!(
                "{} is not saved: its repository is read only.",
                self.loc.path
            );
            kernel::activity::say(why, true, cx);
            return Task::ready(false);
        }
        let Some((load, _)) = &self._load else {
            return Task::ready(false);
        };
        let resource = load.resource().clone();
        self.code.update(cx, |c, cx| c.save(resource, cx))
    }

    pub(super) fn input_focus(&self, cx: &App) -> Option<gpui_kit::FocusHandle> {
        let code =
            || matches!(self.body, Body::Text { .. }).then(|| self.code.read(cx).input_focus(cx));
        (self.preview.as_ref().map(|p| p.read(cx).focus_handle(cx))).or_else(code)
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

    fn can_focus(&self, window: &Window, cx: &App) -> bool {
        crate::dock::can_focus_doc_view(self.viewer, window, cx)
    }

    /// Where the person was reading this file before leaving it, when past line 1.
    pub(super) fn leaving(&self, cx: &App) -> Option<(ScopeId, Location, u32)> {
        if self.reveal || !matches!(self.body, Body::Text { .. }) {
            return None;
        }
        let line = match &self.preview {
            Some(preview) => preview.read(cx).line(cx)?,
            None => {
                let code = self.code.read(cx);
                code.card_line(cx).unwrap_or_else(|| code.line_in_sight(cx))
            }
        };
        (line > 1).then(|| (self.scope.id().clone(), self.loc.clone(), line))
    }

    /// Shows `loc`, keeping the place when it is the same file without a line.
    pub(super) fn show(&mut self, loc: Location, window: &mut Window, cx: &mut Context<Self>) {
        let same_file =
            (&self.loc.repo, &self.loc.rev, &self.loc.path) == (&loc.repo, &loc.rev, &loc.path);
        if same_file
            && loc.line.is_none()
            && !matches!(self.body, Body::Placeholder(_))
            && self.load_error.is_none()
        {
            let since = crate::window::Since::now(window, cx);
            cx.defer_in(window, move |this, window, cx| {
                if since.quiet(window, cx)
                    && this.can_focus(window, cx)
                    && let Some(focus) = this.input_focus(cx)
                {
                    window.focus(&focus, cx);
                }
            });
            return;
        }
        let left = (!same_file).then(|| self.leaving(cx)).flatten();
        if let Some((scope, prev, line)) = left {
            kernel::nav::remember_line(cx, &scope, &prev, line);
        }
        self.loc = loc;
        self.restored = None;
        self.reveal = true;
        if !same_file {
            self.code.update(cx, |c, cx| c.leave(cx));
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
        self.since = Some(crate::window::Since::now(window, cx));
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
        let reveal = std::mem::take(&mut self.reveal);
        let first = !matches!(self.body, Body::Text { .. });
        let editable = self.editable(cx);
        let unsaved = self.code.read(cx).unsaved();
        self.load_error = content::load_error(&content, unsaved || draft.is_some());
        let mut fixed = None;
        let (observed, conflicted) = match content {
            Ok(Loaded::File(Content::Text { text, fixed: why })) => {
                // What was typed before stays, to be saved elsewhere.
                fixed = why.filter(|_| editable && !unsaved && draft.is_none());
                (Some(Some(text)), None)
            }
            Ok(Loaded::File(Content::Conflicted { text, deleted })) => {
                (Some(Some(text)), Some(deleted))
            }
            Ok(Loaded::File(Content::Missing)) if unsaved || draft.is_some() => (Some(None), None),
            _ if unsaved => {
                cx.notify();
                return;
            }
            _ if draft.is_some() => (None, None),
            Ok(Loaded::Image(image)) => return self.show_body(Body::Image(image), cx),
            Ok(Loaded::File(Content::Missing)) => {
                return self.placeholder(format!("File not found: {}", self.loc.path), cx);
            }
            Ok(Loaded::File(Content::Folder)) => {
                return self.placeholder(format!("{} is a folder", self.loc.path), cx);
            }
            Ok(Loaded::File(c)) => return self.placeholder(content::describe(&c), cx),
            Err(_) => return self.placeholder(format!("Could not read {}", self.loc.path), cx),
        };
        let editable = editable && fixed.is_none();
        let (path, line) = (&self.loc.path, self.loc.line.unwrap_or(1));
        // The person may have gone elsewhere while it was read.
        let quiet = self.since.take().is_some_and(|s| s.quiet(window, cx));
        let shown = reveal && quiet && self.can_focus(window, cx);
        let restored = self.restored.take();
        let file = (editable || unsaved).then(|| (self.scope.clone(), self.source()));
        let observed = observed.as_ref().map(|text| text.as_deref());
        let gone = self.code.update(cx, |c, cx| {
            c.set_editable(editable, cx);
            c.set_file(file);
            if let Some(draft) = draft.filter(|_| editable && reveal && !c.unsaved()) {
                c.set_draft(path, observed, draft, window, cx);
            } else if let Some(text) = observed {
                c.set(path, text, !reveal, window, cx);
            }
            if matches!(observed, Some(None)) && !c.unsaved() {
                c.leave(cx);
                return true;
            }
            if let Some(at) = restored {
                c.restore(at, cx);
            } else if reveal {
                c.reveal(line, 1, shown, window, cx);
            }
            if self.loc.rev.is_none() {
                let full = crate::util::checkout_path(&self.loc.repo, &self.loc.path);
                c.attach_plugin(self.scope.clone(), full, Some(self.loc.repo.clone()), cx);
            } else {
                c.detach_plugin(cx);
            }
            false
        });
        if gone {
            return self.placeholder(format!("File not found: {}", self.loc.path), cx);
        }
        let fixed = fixed.map(Into::into);
        self.body = Body::Text { conflicted, fixed };
        if !self.is_markdown() || reveal {
            self.preview = None;
        }
        let edits = self.is_markdown() && reading::edits_markdown(cx);
        self.code.update(cx, |c, cx| c.open(edits, cx));
        if let Some(p) = &self.preview {
            let text = self.code.read(cx).text(cx);
            p.update(cx, |m, cx| m.set_text(text, cx));
        } else if (reveal || first)
            && restored.is_none()
            && self.is_markdown()
            && self.loc.line.is_none()
            && !self.code.read(cx).editing()
        {
            let of = (self.scope.clone(), self.links());
            self.preview = Some(reading::rendered(&self.code, of, shown, window, cx));
        }
        if self.is_markdown() && self.preview.is_none() && editable && !self.code.read(cx).editing()
        {
            self.code.update(cx, |c, cx| c.set_edit(true, cx));
        }
        cx.notify();
    }

    fn is_markdown(&self) -> bool {
        matches!(
            self.body,
            Body::Text {
                conflicted: None,
                ..
            }
        ) && is_markdown(&self.loc.path)
    }

    fn links(&self) -> Links {
        Links::Repo {
            repo: self.loc.repo.clone(),
            rev: self.loc.rev.clone(),
            path: self.loc.path.clone(),
        }
    }

    /// Goes to Edit or to Read.
    fn edit(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let of = (self.is_markdown()).then(|| (self.scope.clone(), self.links()));
        reading::switch(&self.code, &mut self.preview, on, of, window, cx);
        cx.notify();
    }

    fn placeholder(&mut self, text: String, cx: &mut Context<Self>) {
        self.show_body(Body::Placeholder(text.into()), cx);
    }

    fn show_body(&mut self, body: Body, cx: &mut Context<Self>) {
        head::show_body(&mut self.body, body, &mut self.goto, &mut self.preview, cx);
    }

    /// Shows the source and finds words there.
    fn find_in_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        reading::leave_preview(&self.code, self.can_edit(cx), &mut self.preview, cx);
        cx.notify();
        kit::find::open_at(self.code.read(cx).input_focus(cx), window, cx);
    }

    fn open_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.body, Body::Text { .. }) {
            return;
        }
        // Go to Line shows the source without changing what a markdown file opens in.
        reading::leave_preview(&self.code, self.can_edit(cx), &mut self.preview, cx);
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

impl FileView {
    fn head(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (l, scope) = (&self.loc, self.scope.id());
        let name = Workspace::get(cx).name_of_in(scope, &l.repo);
        let place = match &l.rev {
            Some(rev) => Some(format!("{name} @ {rev}")),
            None => (!viewer::is_single_repo(scope, &l.repo, cx)).then(|| name.to_string()),
        };
        let editable = self.can_edit(cx);
        let load = self._load.as_ref().filter(|_| editable);
        let save =
            load.and_then(|(load, _)| Code::save_button(&self.code, load.resource(), window, cx));
        let read_only = self.repo_read_only(cx);
        let plugin_controls = matches!(self.body, Body::Text { .. })
            .then(|| self.code.read(cx).plugin_controls(cx))
            .unwrap_or_default();
        let head = head::head(&l.path, place.as_deref(), read_only, false)
            .children(plugin_controls)
            .children(save);
        let markdown = self.is_markdown();
        if !editable && !markdown {
            return head;
        }
        let source = if markdown {
            self.preview.is_none()
        } else {
            self.code.read(cx).editing()
        };
        let this = cx.weak_entity();
        let reading = head::reading(source, editable, move |on, window, cx| {
            this.update(cx, |v, cx| v.edit(on, window, cx)).ok();
        });
        let (scope, repo, path) = (self.scope.clone(), l.repo.clone(), l.path.clone());
        let council = button("viewer.council", "Council")
            .quiet()
            .tip("Start a council on this plan")
            .on_click(move |_, window, cx| {
                super::api::open_plan_council(
                    scope.clone(),
                    repo.clone(),
                    path.clone(),
                    window,
                    cx,
                );
            });
        head.when(editable && markdown, |h| h.child(council))
            .child(reading)
    }
}

impl Render for FileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = cx.entity_id();
        actions::while_drawn(&self._actions, id, window, cx);
        let resource = self._load.as_ref().map(|(load, _)| load.resource());
        let body = match (&self.body, &self.preview) {
            (Body::Loading, _) => head::loading(),
            (Body::Text { .. }, Some(preview)) => {
                reading::shown(preview, Self::find_in_source, window, cx)
            }
            (Body::Text { .. }, None) => self.code.clone().into_any_element(),
            (Body::Image(image), _) => content::image(image, &self.loc.path, cx).into_any_element(),
            (Body::Placeholder(words), _) => head::instead(words.clone()),
        };
        let failed = self
            .load_error
            .as_ref()
            .zip(resource)
            .map(|(error, resource)| head::failed(error.clone(), resource.clone()));
        let changed = resource.and_then(|r| Code::conflict_bar(&self.code, r, window, cx));
        let bar = matches!(self.body, Body::Text { .. })
            .then(|| self.code.read(cx).plugin_bar(cx))
            .flatten();
        let (conflicted, fixed) = match &self.body {
            Body::Text { conflicted, fixed } => (*conflicted, fixed.clone()),
            _ => (None, None),
        };
        column()
            .size_full()
            .min_h_0()
            .gap(space::SM)
            .child(self.head(window, cx))
            .children(bar)
            .children(fixed.map(|why| banner("file.fixed", why).tone(Tone::Dim)))
            .children(conflicted.map(head::conflicts))
            .children(changed)
            .children(failed)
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

//! A file outside the workspace's repos.

use std::path::PathBuf;
use std::sync::Arc;

use detached_core::drafts::Draft;
use detached_core::types::Content;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, IntoElement, ParentElement, Render,
    RenderImage, SharedString, Styled, Subscription, Task, Window, div,
};

use super::api::Links;
use super::code::{Code, Done, EditLine};
use super::content::{self, Loaded, TabContent};
use super::goto::{Goto, GotoLine};
use super::open::{OpenFrom, open_in};
use super::{head, reading};
use crate::actions::{self, Registration};
use crate::dock::DocKind;
use crate::util::folder_name;
use kernel::calls::{FileSource, Scope, WorkspaceEdit};
use kernel::doc::Doc;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::basis::column;
use kit::controls::button;
use kit::markdown::{Markdown, is_markdown};
use kit::tokens::space;

enum Body {
    Loading,
    Text,
    Image(Arc<RenderImage>),
    Placeholder(SharedString),
}

pub(super) struct Loose {
    path: String,
    scope: Scope,
    editable: bool,
    code: Entity<Code>,
    body: Body,
    load_error: Option<String>,
    preview: Option<Entity<Markdown>>,
    /// Where opening left the keyboard.
    keys: Option<Option<FocusHandle>>,
    goto: Option<(Entity<GotoLine>, Subscription)>,
    repo: Option<PathBuf>,
    _load: (Interest<TabContent>, Subscription),
    _code: [Subscription; 3],
    _actions: Vec<Registration>,
}

impl Loose {
    fn new(path: String, read_only: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scope = Workspace::get(cx).scope().clone();
        let editable = !read_only;
        let resource = content::tab(cx, scope.clone(), FileSource::Loose(path.clone()), editable);
        let sub = cx.observe_in(&resource, window, |this, r, window, cx| {
            if let Some(value) = this
                .code
                .update(cx, |c, cx| c.tab_value(&r, &this.scope, cx))
            {
                this.loaded(value.content, value.repo, value.draft, window, cx);
            }
        });
        let load = Interest::new(resource, cx);
        let code = cx.new(|cx| Code::new(window, cx));
        let _code = [
            cx.observe(&code, |_, _, cx| cx.notify()),
            cx.subscribe_in(&code, window, |v, _, _: &Done, window, cx| {
                v.edit(false, window, cx);
            }),
            cx.subscribe_in(
                &code,
                window,
                |v, _, EditLine(line): &EditLine, window, cx| {
                    if v.can_edit() {
                        v.edit(true, window, cx);
                        v.code
                            .update(cx, |c, cx| c.reveal(*line, 1, true, window, cx));
                    }
                },
            ),
        ];
        let view = Loose {
            code,
            path,
            scope,
            editable,
            body: Body::Loading,
            load_error: None,
            preview: None,
            keys: None,
            goto: None,
            repo: None,
            _load: (load, sub),
            _code,
            _actions: Self::register(cx),
        };
        cx.defer_in(window, |this, window, cx| {
            this.keys = Some(window.focused(cx));
        });
        view
    }

    fn register(cx: &mut Context<Self>) -> Vec<Registration> {
        let save_target = cx.weak_entity();
        let this = cx.weak_entity();
        let save = move |_: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| v.save(cx).detach()).ok();
        };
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
        let run_check = cx.weak_entity();
        let this = cx.weak_entity();
        let run_mark = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| {
                if v.preview.is_none() && matches!(v.body, Body::Text) {
                    v.code.update(cx, |c, cx| c.run_here(window, cx));
                }
            })
            .ok();
        };
        vec![
            actions::register_when(
                cx,
                "file.save",
                move |cx| save_target.upgrade().is_some_and(|v| v.read(cx).can_edit()),
                save,
            ),
            actions::register_when(
                cx,
                "file.edit",
                move |cx| edit_target.upgrade().is_some_and(|v| v.read(cx).can_edit()),
                edit,
            ),
            actions::register_when(
                cx,
                "editor.gotoLine",
                move |cx| {
                    goto_target
                        .upgrade()
                        .is_some_and(|v| matches!(v.read(cx).body, Body::Text))
                },
                goto,
            ),
            actions::register_when(
                cx,
                "file.run",
                move |cx| {
                    run_check.upgrade().is_some_and(|v| {
                        let v = v.read(cx);
                        v.preview.is_none()
                            && matches!(v.body, Body::Text)
                            && v.code.read(cx).has_plugin_marks(cx)
                    })
                },
                run_mark,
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

    fn loaded(
        &mut self,
        content: Result<Loaded, String>,
        repo: Option<PathBuf>,
        draft: Option<Draft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.repo = repo;
        let first = matches!(self.body, Body::Loading | Body::Placeholder(_));
        let unsaved = self.code.read(cx).unsaved();
        // The person may have gone elsewhere while it was read.
        let left = self.keys.take().is_some_and(|at| at != window.focused(cx));
        let focus = first && !left && crate::dock::can_focus_doc_view(cx.entity_id(), cx);
        self.load_error = content::load_error(&content, unsaved || draft.is_some());
        let observed = match content {
            Ok(Loaded::File(Content::Text { text, .. })) => Some(Some(text)),
            Ok(Loaded::File(Content::Missing)) if unsaved || draft.is_some() => Some(None),
            _ if unsaved => {
                cx.notify();
                return;
            }
            _ if draft.is_some() => None,
            Ok(Loaded::Image(image)) => return self.show_body(Body::Image(image), cx),
            Ok(Loaded::File(c)) => {
                return self.show_body(Body::Placeholder(content::describe(&c).into()), cx);
            }
            Err(_) => {
                return self.show_body(
                    Body::Placeholder(format!("Could not read {}", self.path).into()),
                    cx,
                );
            }
        };
        let previous = self.preview.as_ref().map(|_| self.code.read(cx).text(cx));
        let observed = observed.as_ref().map(|text| text.as_deref());
        let gone = self.code.update(cx, |c, cx| {
            c.set_editable(self.editable, cx);
            c.set_file(
                self.editable
                    .then(|| (self.scope.clone(), FileSource::Loose(self.path.clone()))),
            );
            if let Some(draft) = draft.filter(|_| first && !c.unsaved()) {
                c.set_draft(&self.path, observed, draft, window, cx);
            } else if let Some(text) = observed {
                c.set(&self.path, text, true, window, cx);
            }
            if matches!(observed, Some(None)) && !c.unsaved() {
                c.leave(cx);
                return true;
            }
            let repo = self.repo.as_ref().map(|r| r.to_string_lossy().into_owned());
            c.attach_plugin(self.scope.clone(), self.path.clone(), repo, cx);
            false
        });
        if gone {
            return self.show_body(
                Body::Placeholder(content::describe(&Content::Missing).into()),
                cx,
            );
        }
        self.body = Body::Text;
        let edits = self.is_markdown() && reading::edits_markdown(cx);
        self.code.update(cx, |c, cx| c.open(edits, cx));
        if let (Some(preview), Some(previous)) = (&self.preview, previous) {
            let text = self.code.read(cx).text(cx);
            if text != previous {
                preview.update(cx, |m, cx| m.set_text(text, cx));
            }
        } else if first {
            if self.is_markdown() && !self.code.read(cx).editing() {
                let of = (self.scope.clone(), self.links());
                self.preview = Some(reading::rendered(&self.code, of, focus, window, cx));
            } else if focus {
                self.code.update(cx, |c, cx| c.focus(window, cx));
            }
        }
        cx.notify();
    }

    fn show_body(&mut self, body: Body, cx: &mut Context<Self>) {
        head::show_body(&mut self.body, body, &mut self.goto, &mut self.preview, cx);
    }

    fn open_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.body, Body::Text) {
            return;
        }
        reading::leave_preview(&self.code, &mut self.preview, self.can_edit(), cx);
        let goto = cx.new(|cx| GotoLine::new(window, cx));
        let events = cx.subscribe_in(&goto, window, |this: &mut Self, _, e, window, cx| {
            this.goto = None;
            match *e {
                Goto::To(line, col) => {
                    this.code
                        .update(cx, |c, cx| c.reveal(line, col, true, window, cx));
                }
                Goto::Back => this.code.update(cx, |c, cx| c.focus(window, cx)),
                Goto::Closed => {}
            }
            cx.notify();
        });
        self.goto = Some((goto, events));
        cx.notify();
    }

    /// Shows the source and finds words there.
    fn find_in_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        reading::leave_preview(&self.code, &mut self.preview, self.can_edit(), cx);
        cx.notify();
        kit::find::open_at(self.code.read(cx).input_focus(cx), window, cx);
    }

    fn is_markdown(&self) -> bool {
        matches!(self.body, Body::Text) && is_markdown(&self.path)
    }

    /// Whether it is a text that can be changed.
    fn can_edit(&self) -> bool {
        self.editable && matches!(self.body, Body::Text)
    }

    fn links(&self) -> Links {
        Links::Loose {
            path: PathBuf::from(&self.path),
        }
    }

    /// Goes to Edit or to Read.
    fn edit(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let of = (self.is_markdown()).then(|| (self.scope.clone(), self.links()));
        reading::switch(&self.code, &mut self.preview, on, of, window, cx);
        cx.notify();
    }

    fn draft(&self, cx: &App) -> Option<(PathBuf, Draft)> {
        let draft = self.code.read(cx).draft(cx)?;
        Some((PathBuf::from(&self.path), draft))
    }

    fn discard(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.code.update(cx, |c, cx| c.discard(cx))
    }

    fn save(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        if !self.editable {
            return Task::ready(true);
        }
        let resource = self._load.0.resource().clone();
        self.code.update(cx, |c, cx| c.save(resource, cx))
    }
}

impl Render for Loose {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = cx.entity_id();
        actions::while_drawn(&self._actions, id, window, cx);
        let body = match (&self.body, &self.preview) {
            (Body::Loading, _) => head::loading(),
            (Body::Text, Some(preview)) => {
                reading::shown(preview, Self::find_in_source, window, cx)
            }
            (Body::Text, None) => self.code.clone().into_any_element(),
            (Body::Image(image), _) => content::image(image, &self.path, cx).into_any_element(),
            (Body::Placeholder(words), _) => head::instead(words.clone()),
        };
        let add = self.repo.as_ref().and_then(|root| {
            let root = root.to_string_lossy().into_owned();
            if (Workspace::get(cx).repo_in(self.scope.id(), &root)).is_some() {
                return None;
            }
            let loose = self.path.clone();
            let path = PathBuf::from(&self.path);
            let scope = self.scope.clone();
            let add = button("loose.add", format!("Add {}", folder_name(&root)))
                .tip("Adds the repository it is in to the workspace")
                .on_click(move |_, window, cx| {
                    let (loose, path, target, repo) =
                        (loose.clone(), path.clone(), scope.clone(), root.clone());
                    let win = window.window_handle();
                    crate::repos::workspace_then(
                        &scope,
                        WorkspaceEdit::AddFolder(root.clone()),
                        cx,
                        move |id, cx| {
                            let Some(id) = id else {
                                return open_in(
                                    cx,
                                    vec![path],
                                    OpenFrom::AddedRepo(target, repo, Some((loose, win))),
                                );
                            };
                            let old = target.id().clone();
                            let ready = crate::repos::ready_workspace(&target, id.clone(), cx);
                            kernel::spawn(cx, async move |cx| match ready.await {
                                Ok(next) => cx.update(|cx| {
                                    if Workspace::get(cx).scope().id() == &old {
                                        crate::repos::select_workspace(&next, id, cx);
                                    }
                                    open_in(cx, vec![path], OpenFrom::AddedRepo(next, repo, None));
                                }),
                                Err(error) => {
                                    cx.update(|cx| {
                                        kernel::activity::say(error.to_string(), true, cx)
                                    });
                                }
                            })
                            .detach();
                        },
                    )
                    .detach();
                });
            Some(add)
        });
        let editable = self.can_edit();
        let markdown = self.is_markdown();
        let reading = (editable || markdown).then(|| {
            let source = if markdown {
                self.preview.is_none()
            } else {
                self.code.read(cx).editing()
            };
            let this = cx.weak_entity();
            head::reading(source, editable, move |on, window, cx| {
                this.update(cx, |v, cx| v.edit(on, window, cx)).ok();
            })
        });
        let shown = self.path.replace('\\', "/");
        let resource = self._load.0.resource();
        let failed = self
            .load_error
            .clone()
            .map(|error| head::failed(error, resource.clone()));
        let plugin_controls = matches!(self.body, Body::Text)
            .then(|| self.code.read(cx).plugin_controls(cx))
            .unwrap_or_default();
        let bar = matches!(self.body, Body::Text)
            .then(|| self.code.read(cx).plugin_bar(cx))
            .flatten();
        column()
            .size_full()
            .min_h_0()
            .gap(space::SM)
            .child(
                head::head(&shown, None, false, false)
                    .children(plugin_controls)
                    .children(Code::save_button(&self.code, resource, window, cx))
                    .children(reading)
                    .children(add),
            )
            .children(bar)
            .children(Code::conflict_bar(&self.code, resource, window, cx))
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

pub struct LooseDocs;

impl DocKind for LooseDocs {
    fn view(&self, doc: &mut Doc, read_only: bool, window: &mut Window, cx: &mut App) -> AnyView {
        let Doc::Loose(path) = doc else {
            unreachable!()
        };
        let path = path.clone();
        cx.new(|cx| Loose::new(path, read_only, window, cx)).into()
    }

    fn activated(&self, view: &AnyView, window: &mut Window, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<Loose>() {
            actions::raise(&v.read(cx)._actions, cx);
        }
        if let Some(focus) = self.input_focus(view, cx) {
            window.focus(&focus, cx);
        }
    }

    fn input_focus(&self, view: &AnyView, cx: &App) -> Option<gpui_kit::FocusHandle> {
        let view = view.clone().downcast::<Loose>().ok()?;
        let view = view.read(cx);
        let code = || matches!(view.body, Body::Text).then(|| view.code.read(cx).input_focus(cx));
        (view.preview.as_ref().map(|p| p.read(cx).focus_handle(cx))).or_else(code)
    }

    fn unsaved(&self, view: &AnyView, cx: &App) -> bool {
        let unsaved = |v: Entity<Loose>| v.read(cx).code.read(cx).unsaved();
        view.clone().downcast::<Loose>().is_ok_and(unsaved)
    }

    fn runs(&self, view: &AnyView, cx: &App) -> bool {
        let runs = |v: Entity<Loose>| v.read(cx).code.read(cx).runs(cx);
        view.clone().downcast::<Loose>().is_ok_and(runs)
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

    fn closing(&self, doc: &Doc, scope: &kernel::calls::ScopeId, _: &str, cx: &mut App) {
        if let Doc::Loose(path) = doc {
            let (scope, path) = (scope.clone(), path.clone());
            cx.defer(move |cx| super::result::forget_file(&scope, &path, cx));
        }
    }
}

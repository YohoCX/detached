//! The sheet that makes a private file of a plugin (e.g. under `Requests`).

use gpui_kit::{
    App, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, SharedString,
    Subscription, Window,
};
use kernel::calls::Scope;
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::{FieldEvent, FieldState, button, field};
use kit::patterns::{said, sheet};

use crate::files::plugin;
use crate::{panel, window};

const NEW: &str = "tree.private.new";

pub(super) fn new_file(
    repo: String,
    kind: String,
    default_ext: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let form = cx.new(|cx| NewPrivate::new(repo, kind, default_ext, window, cx));
    window::float(NEW, form, window, cx);
}

struct NewPrivate {
    scope: Scope,
    session: String,
    repo: String,
    kind: String,
    default_ext: Option<String>,
    field: Entity<FieldState>,
    error: Option<SharedString>,
    busy: bool,
    _sub: Subscription,
}

impl NewPrivate {
    fn new(
        repo: String,
        kind: String,
        default_ext: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = match &default_ext {
            Some(ext) => format!("name.{ext}"),
            None => "File name".into(),
        };
        let field = cx.new(|cx| FieldState::new(window, cx).placeholder(placeholder));
        let _sub = cx.subscribe_in(
            &field,
            window,
            |this, _, e: &FieldEvent, window, cx| match e {
                FieldEvent::PressEnter { .. } => this.create(window, cx),
                FieldEvent::Change => {
                    this.error = None;
                    cx.notify();
                }
                _ => {}
            },
        );
        let w = Workspace::get(cx);
        Self {
            scope: w.scope().clone(),
            session: w.session_id().to_owned(),
            repo,
            kind,
            default_ext,
            field,
            error: None,
            busy: false,
            _sub,
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut name = self.field.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.error = Some("Enter a file name".into());
            cx.notify();
            return;
        }
        if !name.contains('.')
            && let Some(ext) = &self.default_ext
        {
            name = format!("{name}.{ext}");
        }
        let (repo, kind) = (self.repo.clone(), self.kind.clone());
        let write = self.scope.plugin_private_new(cx, repo, kind, name);
        self.busy = true;
        self.error = None;
        cx.notify();
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let path = match write.await {
                Ok(path) => path,
                Err(e) => {
                    return crate::tell(&this, cx, e.to_string(), |this, why, cx| {
                        (this.busy, this.error) = (false, Some(why.to_owned().into()));
                        cx.notify();
                        true
                    });
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let (scope_id, session) = (this.scope.id().clone(), this.session.clone());
                let is_here = move |cx: &App| {
                    let w = Workspace::get(cx);
                    w.scope_id() == &scope_id && w.session_id() == session
                };
                let doc = Doc::Loose(path.to_string_lossy().into_owned());
                if window::afloat(window, cx) == Some(NEW) {
                    window::sink(window, cx);
                }
                plugin::opens_from(&this.scope, &path.to_string_lossy(), &this.repo, cx);
                if is_here(cx) {
                    window.defer(cx, move |w, cx| {
                        if is_here(cx) {
                            panel::open_doc(doc, w, cx);
                        }
                    });
                }
            });
        })
        .detach();
    }
}

impl Render for NewPrivate {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self
            .error
            .clone()
            .map(|e| said("tree.private.error", e, Tone::Bad));
        let empty_name = self.field.read(cx).value().trim().is_empty();
        let title = format!("New file in {}", self.kind);
        sheet(NEW, title, |w, cx| window::sink(w, cx))
            .first(&self.field.focus_handle(cx))
            .child(field("tree.private.name", &self.field, "File name"))
            .children(error)
            .act(
                button("tree.private.cancel", "Cancel")
                    .disabled(self.busy)
                    .on_click(|_, w, cx| window::sink(w, cx)),
            )
            .act(
                button("tree.private.create", "Create")
                    .main()
                    .busy(self.busy)
                    .grey(empty_name.then_some("Give it a name first"))
                    .on_click(cx.listener(|this, _, w, cx| this.create(w, cx))),
            )
    }
}

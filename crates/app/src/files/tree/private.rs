//! Prompt to create a new private file for a plugin (e.g. under `Requests`).

use gpui_kit::{
    AppContext, Context, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Window,
};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use kit::basis::{column, row, small};
use kit::controls::{FieldEvent, FieldState, button, field};
use kit::patterns::said;
use kit::tokens::space;
use kit::{TestSupportExt, Tone};

use super::at::Done;
use crate::panel;

pub(super) struct NewPrivate {
    repo: String,
    kind: String,
    default_ext: Option<String>,
    field: Entity<FieldState>,
    error: Option<SharedString>,
    busy: bool,
    _sub: Subscription,
}

impl EventEmitter<Done> for NewPrivate {}

impl NewPrivate {
    pub(super) fn new(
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
        let field = cx.new(|cx| {
            FieldState::new(window, cx)
                .placeholder(placeholder)
                .clean_on_escape()
        });
        field.update(cx, |f, cx| f.focus(window, cx));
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
        Self {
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
        let scope = Workspace::get(cx).scope().clone();
        let write = scope.plugin_private_new(cx, self.repo.clone(), self.kind.clone(), name);
        self.busy = true;
        self.error = None;
        cx.notify();
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let result = write.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(path) => {
                        let doc = Doc::Loose(path.to_string_lossy().into_owned());
                        cx.emit(Done);
                        window.defer(cx, move |w, cx| panel::open_doc(doc, w, cx));
                    }
                    Err(err) => {
                        this.error = Some(err.to_string().into());
                        cx.notify();
                    }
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
        column()
            .id("tree.private.new")
            .test_support()
            .w_full()
            .gap(space::SM)
            .p(space::SM)
            .child(small(format!("New file in {}", self.kind)).strong())
            .child(field("tree.private.name", &self.field, "File name"))
            .children(error)
            .child(
                row()
                    .justify_end()
                    .gap(space::XS)
                    .child(
                        button("tree.private.cancel", "Cancel")
                            .quiet()
                            .disabled(self.busy)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Done))),
                    )
                    .child(
                        button("tree.private.create", "Create")
                            .main()
                            .disabled(self.busy || empty_name)
                            .on_click(cx.listener(|this, _, w, cx| this.create(w, cx))),
                    ),
            )
    }
}

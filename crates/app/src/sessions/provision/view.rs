//! The sheet that adds a repository to a mission, puts it away, brings it back and takes its trees.

mod form;
mod result;
mod trees;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, Div, ElementId, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use kernel::activity::{Activity, Op};
use kit::Tone;
use kit::basis::{code, column, small, tiny};
use kit::controls::{Button, FieldState, button, field};
use kit::patterns::{Banner, banner, sheet};
use kit::tokens::{BOX, space};

use super::{Dialog, Manage, Sheet};

pub(in crate::sessions) use trees::cleanup_text;

type Act = fn(&mut Sheet, &mut Window, &mut Context<Sheet>);

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(dialog) = self.dialog.as_ref().filter(|_| self.in_scope(cx)) else {
            return div().into_any_element();
        };
        let title = match dialog {
            Dialog::Form(f) => format!("Add a repository to {}", f.set.name),
            Dialog::Manage(m) => match m.mode {
                Manage::Archive => format!("Archive {}?", m.set.name),
                Manage::Resume(_) => format!("Bring back {}?", m.set.name),
                Manage::Cleanup(Some(_)) => "Take out of the mission".into(),
                Manage::Cleanup(None) => "Remove worktrees".into(),
            },
            Dialog::Result(_, set) if self.busy => format!("Preparing {}", set.name),
            Dialog::Result(_, set) => set.name.clone(),
        };
        let body = match dialog {
            Dialog::Form(form) => self.form(form, cx),
            Dialog::Manage(m) => self.management(m, cx),
            Dialog::Result(scope, set) => self.outcome(scope, set, cx),
        };
        let main = match dialog {
            Dialog::Form(form) => Some(self.add_button(form, cx)),
            Dialog::Manage(m) => Some(self.manage_button(m, cx)),
            Dialog::Result(_, set) => self.archive_button(set, cx),
        };
        let error = self.error.clone();
        let error = error.map(|e| banner("sessions.provision.error", e).tone(Tone::Bad));
        let op = (self.busy && !matches!(dialog, Dialog::Result(..)))
            .then(|| self.current_op(cx))
            .flatten();
        let this = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut App| {
            _ = this.update(cx, |s, cx| s.close(cx));
        };
        let over = sheet("sessions.provision", title, close)
            .child(body.children(error).children(op.map(progress)))
            .act(
                self.act(
                    "sessions.provision.cancel",
                    "Cancel",
                    |s, _, cx| s.close(cx),
                    cx,
                )
                .quiet(),
            );
        match main {
            Some(main) => over.act(main),
            None => over,
        }
        .into_any_element()
    }
}

impl Sheet {
    pub(super) fn current_op(&self, cx: &App) -> Option<Op> {
        let (scope, tag) = self.op.as_ref()?;
        Activity::global(cx)
            .read(cx)
            .ops_in(scope.id())
            .find(|op| op.tag.as_ref() == Some(tag))
            .cloned()
    }

    fn act(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        act: Act,
        cx: &Context<Self>,
    ) -> Button {
        button(id, label).on_click(cx.listener(move |s, _, window, cx| act(s, window, cx)))
    }
}

/// What a running step says.
fn progress(op: Op) -> impl IntoElement {
    let lines = op.recent.into_iter().map(|line| code(line).dim());
    column()
        .id("sessions.provision.progress")
        .aria_label(op.line)
        .gap_0()
        .children(lines)
        .test_support()
}

/// What belongs to the row over it, under its words.
fn beneath() -> Div {
    column().pl(BOX + space::SM).gap(space::SM).items_start()
}

fn warning(id: impl Into<ElementId>, words: impl Into<SharedString>) -> Banner {
    banner(id, words).tone(Tone::Waits)
}

fn quiet(words: impl Into<SharedString>) -> impl IntoElement {
    small(words).dim().wraps()
}

fn named(id: impl Into<ElementId>, name: &'static str, state: &Entity<FieldState>) -> Div {
    let name_over = tiny(name).dim();
    column()
        .w_full()
        .gap(space::XS)
        .child(name_over)
        .child(field(id, state, name))
}

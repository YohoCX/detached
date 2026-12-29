//! The sheet with the messages written for the staged files.

use gpui_kit::{AnyElement, App, ClipboardItem, Context, IntoElement, ParentElement, Window, div};
use kernel::workset::acceptance::{self, Draft};
use kernel::workspace::Workspace;
use kit::basis::{code, column, small};
use kit::controls::button;
use kit::patterns::{Sheet, empty, sheet};

use super::Mission;
use super::facts::set;

impl Mission {
    /// Has a message written for each repository with staged files.
    pub(super) fn write_message(&mut self, cx: &mut Context<Self>) {
        let Some(id) = set(cx).map(|set| set.id.clone()) else {
            return;
        };
        let scope = Workspace::get(cx).scope().clone();
        let facts = self.facts.read(cx);
        for row in facts.repos.iter().filter_map(|r| facts.row(&r.path, cx)) {
            if let (Ok(Some(staged)), Some(selection)) = (&row.staged, row.selection()) {
                let done = scope.draft_commit_message(cx, id.clone(), selection, staged.clone());
                super::acts::report(done, cx);
            }
        }
        self.message = true;
        cx.notify();
    }

    pub(super) fn message_sheet(&self, cx: &Context<Self>) -> Sheet {
        let w = Workspace::get(cx);
        let run = acceptance::peek(cx, w.scope().id(), w.session_id());
        let mut bodies: Vec<AnyElement> = Vec::new();
        for (i, repo) in self.facts.read(cx).repos.iter().enumerate() {
            let Some(draft) = run.and_then(|run| run.drafts.get(&repo.path)) else {
                continue;
            };
            let body = match draft {
                Draft::Running(op) => {
                    let (path, op) = (repo.path.clone(), *op);
                    let stop = button(("message.stop", op as usize), "Stop").on_click(
                        move |_, _, cx: &mut App| {
                            let w = Workspace::get(cx);
                            let (scope, id) = (w.scope(), w.session_id().to_owned());
                            let done = scope.cancel_commit_draft(cx, id, path.clone(), op);
                            super::acts::report(done, cx);
                        },
                    );
                    column()
                        .child(small("Reading the staged files…").dim())
                        .child(div().child(stop))
                }
                Draft::Ready(message) => {
                    let words = message.text.clone();
                    let copy =
                        button(("message.copy", i), "Copy").on_click(move |_, _, cx: &mut App| {
                            cx.write_to_clipboard(ClipboardItem::new_string(words.clone()));
                        });
                    let old = message
                        .stale
                        .then(|| small("The staged files have changed since.").dim());
                    column()
                        .child(code(message.text.clone()).wraps())
                        .children(old)
                        .child(div().child(copy))
                }
            };
            let named = column()
                .child(small(repo.name.clone()).strong())
                .child(body);
            bodies.push(named.into_any_element());
        }
        if bodies.is_empty() {
            bodies.push(empty("Nothing was written.").into_any_element());
        }
        let again = cx.listener(|this, _, _, cx| this.write_message(cx));
        let view = cx.entity();
        let close = move |_: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| {
                this.message = false;
                cx.notify();
            });
        };
        sheet("mission.message", "Commit message", close)
            .children(bodies)
            .act(button("message.again", "Write again").on_click(again))
    }
}

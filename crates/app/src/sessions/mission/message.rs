//! The sheet with the messages written for the staged files.

use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, IntoElement, ParentElement, SharedString, Window, div,
};
use kernel::workset::acceptance::{self, Draft};
use kernel::workspace::Workspace;
use kit::basis::{code, column, small};
use kit::controls::{Button, button};
use kit::patterns::{Sheet, empty, sheet};

use super::Mission;
use super::facts::set;

impl Mission {
    /// Has a message written for each repository with staged files; one that has its message is
    /// left out, unless `all` are to be written again.
    pub(super) fn write_message(&mut self, all: bool, cx: &mut Context<Self>) {
        let Some(id) = set(cx).map(|set| set.id.clone()) else {
            return;
        };
        let scope = Workspace::get(cx).scope().clone();
        let run = acceptance::peek(cx, scope.id(), &id);
        let has = |repo: &str| match run.and_then(|run| run.drafts.get(repo)) {
            Some(Draft::Running(_)) => true,
            Some(Draft::Ready(message)) => !all && !message.stale,
            None => false,
        };
        let facts = self.facts.read(cx);
        let lacking: Vec<_> = (facts.repos.iter())
            .filter(|repo| !has(&repo.path))
            .filter_map(|repo| facts.row(&repo.path, cx))
            .collect();
        for row in lacking {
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
        let facts = self.facts.read(cx);
        for repo in &facts.repos {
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
                    let staged = facts.row(&repo.path, cx).map(|row| &row.staged);
                    let is_other = staged.is_some_and(|now| {
                        now.as_ref().ok().and_then(Option::as_ref) != Some(&message.staged)
                    });
                    let words = message.text.clone();
                    let end = match message.stale || is_other {
                        true => div().child(small("The staged files have changed since.").dim()),
                        false => div().child(copies(&repo.path, words)),
                    };
                    column()
                        .child(code(message.text.clone()).wraps())
                        .child(end)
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
        let again = cx.listener(|this, _, _, cx| this.write_message(true, cx));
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

fn copies(repo: &str, words: String) -> Button {
    let id = SharedString::from(format!("message.copy.{repo}"));
    button(id, "Copy").on_click(move |_, _, cx: &mut App| {
        cx.write_to_clipboard(ClipboardItem::new_string(words.clone()));
    })
}

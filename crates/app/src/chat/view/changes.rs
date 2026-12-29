use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use detached_core::docs::Need;
use detached_core::git::snapshot::{Restore, Skip};
use detached_core::types::{FileChange, Side};
use gpui_kit::{
    AnyElement, App, FocusHandle, InteractiveElement, IntoElement, ParentElement, SharedString,
    Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::ChatAction;
use kernel::doc::{DiffDoc, Doc, Location};
use kernel::session::{Back, Item, RestoreAction};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{column, row, small, tiny};
use kit::controls::{Button, button, counts, item, menu};
use kit::patterns::{ask, list_row};
use kit::tokens::{CHEVRON, space};

use super::layout::path_items;
use super::transcript::{FocusSpec, RowCtx, bind_focus};
use super::{At, ChatView};
use crate::files::changed_row;
use crate::util::{Status, count_label, status_of};

impl ChatView {
    pub(super) fn prepare_changes_focus(
        &self,
        from: usize,
        feed: &[At],
        window: &mut Window,
        cx: &mut App,
    ) -> HashMap<String, FocusHandle> {
        let (local, specs) = {
            let chat = self.session.read(cx);
            let mut specs = Vec::new();
            if let Some(&first) = feed.get(from) {
                let session_ix = first.0;
                let mut j = from;
                while let Some(&at) = feed.get(j).filter(|at| at.0 == session_ix) {
                    let Some(session) = chat.sessions.get(at.0) else {
                        break;
                    };
                    let session_id = session.entity_id();
                    match session.read(cx).items.get(at.1) {
                        Some(Item::Changes { repo, files, .. }) => {
                            if self.changed_files.contains(&at) {
                                for (k, f) in files.iter().enumerate() {
                                    let reveal = (status_of(f) != Status::Deleted).then(|| {
                                        PathBuf::from(crate::util::checkout_path(repo, &f.path))
                                    });
                                    specs.push(FocusSpec {
                                        key: format!("chat.file.focus.{session_id:?}.{}.{k}", at.1),
                                        tab: false,
                                        reveal,
                                    });
                                }
                            }
                        }
                        Some(Item::Docs { .. }) => {}
                        _ => break,
                    }
                    j += 1;
                }
            }
            (chat.scope().is_local(), specs)
        };
        bind_focus(specs, local, window, cx)
    }

    pub(super) fn changes_row(
        &self,
        from: usize,
        feed: &[At],
        ctx: &RowCtx,
        cx: &App,
    ) -> Option<AnyElement> {
        let &(session, _) = feed.get(from)?;
        let items = &self.session.read(cx).sessions.get(session)?.read(cx).items;
        let rows = feed[from..]
            .iter()
            .take_while(|at| at.0 == session)
            .map_while(|&at| match items.get(at.1)? {
                item @ (Item::Changes { .. } | Item::Docs { .. }) => Some((at, item)),
                _ => None,
            })
            .enumerate()
            .filter(|(_, (_, item))| matches!(item, Item::Changes { .. }))
            .map(|(i, (at, item))| self.changes(from + i, at, item, ctx, cx));
        Some(column().gap(space::XS).children(rows).into_any_element())
    }

    /// The docs whose covered files the turn changed, and a button that asks the agent to update them.
    pub(super) fn docs(&self, i: usize, repo: &str, needs: &[Need], cx: &App) -> AnyElement {
        let label = needs.iter().map(|n| format!("`{}` {}", n.doc, n.section));
        let label = format!("Docs may need: {}", label.collect::<Vec<_>>().join(", "));
        let docs = needs.iter().enumerate().map(|(j, n)| {
            let loc = Location {
                repo: repo.into(),
                rev: None,
                path: n.doc.clone(),
                line: None,
                doc: None,
            };
            list_row(
                SharedString::from(format!("chat.docs.{i}.{j}")),
                n.doc.clone(),
            )
            .beside_text()
            .aside(n.section.clone())
            .on_click(move |_, _, cx| kernel::nav::open(cx, loc.clone()))
        });
        let prompt = kernel::docs::prompt(repo, needs);
        let why = self.send_blocked(cx).or_else(|| {
            self.session
                .read(cx)
                .busy(cx)
                .then_some("The agent works now")
        });
        let me = self.me.clone();
        let update = button(("chat.docs.ask", i), "Update them")
            .grey(why)
            .on_click(move |_, _, cx| {
                me.update(cx, |this, cx| this.give(prompt.clone(), vec![], cx))
                    .ok();
            });
        let head = row()
            .child(small("Docs may be out of date").dim())
            .child(update);
        self.row(i, label)
            .child(head)
            .child(column().gap_0().mx(-space::SM).children(docs))
            .into_any_element()
    }

    fn changes(&self, i: usize, at: At, item: &Item, ctx: &RowCtx, cx: &App) -> AnyElement {
        let Item::Changes {
            id,
            repo,
            files,
            lines,
            back,
            ..
        } = item
        else {
            return div().into_any_element();
        };
        let chat = self.session.read(cx);
        let mut title = count_label(files.len(), "file changed", "files changed");
        if chat.repo != *repo {
            title += &format!(" in {}", Workspace::get(cx).name_of(repo));
        }
        let state = match back {
            Back::Idle => "",
            Back::Failed(_) => "failed",
            Back::Working => "working",
            Back::Planned { .. } => "planned",
            Back::Done { .. } => "restored",
        };
        let restored = matches!(back, Back::Done { .. } | Back::Planned { undoes: true, .. });
        let online = crate::chat::connected(chat, cx);
        let restore =
            |label| self.restore_button(("chat.back", i), label, at, id, RestoreAction::Plan, cx);
        let action = match back {
            Back::Planned { .. } => None,
            Back::Done { .. } => Some(restore("Undo")),
            _ => Some(restore("Restore").busy(matches!(back, Back::Working))),
        };
        let open = self.changed_files.contains(&at);
        let me = self.me.clone();
        let show = button(("chat.files", i), title.clone())
            .quiet()
            .tip("Edits anyone made in this folder during the turn show here too")
            .on_click(move |_, _, cx| {
                me.update(cx, |this, cx| {
                    if !this.changed_files.remove(&at) {
                        this.changed_files.insert(at);
                    }
                    cx.notify();
                })
                .ok();
            });
        let head = row()
            .gap(space::XS)
            .child(div().ml(-space::WORDS).flex_none().child(show))
            .children(lines.map(|(added, removed)| counts(added, removed)))
            .children(restored.then(|| tiny("Restored").faint()))
            .children(action.filter(|_| online).map(Button::quiet));
        let detail = match back {
            Back::Failed(e) => Some(
                small(format!("Could not restore: {e}"))
                    .tone(Tone::Bad)
                    .wraps()
                    .into_any_element(),
            ),
            Back::Planned {
                id: to,
                plan,
                undoes,
            } => {
                let act = |name, label: String, action| {
                    self.restore_button((name, i), label, at, id, action, cx)
                };
                Some(plan_card(i, to, (plan, *undoes), online, act).into_any_element())
            }
            _ => None,
        };
        self.row(i, format!("{title} {state}").trim_end().to_owned())
            .child(head)
            .children(open.then(|| self.changed(i, at, item, ctx, cx)))
            .children(detail)
            .into_any_element()
    }

    fn restore_button(
        &self,
        id: (&'static str, usize),
        label: impl Into<SharedString>,
        at: At,
        change: &str,
        action: RestoreAction,
        cx: &App,
    ) -> Button {
        let chat = self.session.read(cx);
        let entry = chat.sessions[at.0].read(cx).entry_id().to_owned();
        let (session, change) = (self.session.clone(), change.to_owned());
        button(id, label)
            .grey(chat.busy(cx).then_some("The agent works now"))
            .on_click(move |_, _, cx| {
                let action = ChatAction::Restore {
                    entry: entry.clone(),
                    change: change.clone(),
                    action: action.clone(),
                };
                crate::chat::command(&session, action, cx);
            })
    }

    /// The files of a change, each with its diff.
    fn changed(&self, i: usize, at: At, item: &Item, ctx: &RowCtx, cx: &App) -> AnyElement {
        let Item::Changes {
            repo,
            start,
            end,
            files,
            ..
        } = item
        else {
            return div().into_any_element();
        };
        let session = self.session.read(cx).sessions[at.0].entity_id();
        let rows = files.iter().enumerate().map(|(j, f)| {
            let doc = Doc::Diff(DiffDoc {
                repo: repo.clone(),
                path: f.path.clone(),
                orig_path: f.orig_path.clone(),
                left: Side::Rev { rev: start.clone() },
                right: Side::Rev { rev: end.clone() },
            });
            let focus = format!("chat.file.focus.{session:?}.{}.{j}", at.1);
            div()
                .when_some(ctx.focus.get(&focus), |d, focus| d.track_focus(focus))
                .child(self.changed_file((i, j), repo, f, doc, cx))
        });
        column()
            .gap_0()
            .pl(CHEVRON)
            .children(rows)
            .into_any_element()
    }

    fn changed_file(
        &self,
        (i, j): (usize, usize),
        repo: &str,
        f: &FileChange,
        doc: Doc,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let chat = self.session.read(cx);
        let scope = chat.scope().clone();
        let local = scope.is_local();
        let owner = chat.owner().map(|(_, id)| id.to_owned());
        let owner = owner.unwrap_or_else(|| detached_core::sessions::MAIN.to_owned());
        let open = Rc::new(move |w: &mut Window, cx: &mut App| {
            let here = Workspace::get(cx);
            if here.scope().id() != &scope || here.session_id() != owner {
                return;
            }
            crate::dock::open_beside(doc.clone(), false, w, cx);
            if Workspace::get(cx).shown() == Some(&doc) {
                let (tabs, active) = crate::dock::focused_tabs(cx);
                if let Some((tab, _)) = tabs.get(active) {
                    crate::dock::select_tab(*tab, w, cx);
                }
            }
        });
        let press = open.clone();
        let (rel, abs) = (f.path.clone(), crate::util::checkout_path(repo, &f.path));
        let on_disk = local && status_of(f) != Status::Deleted;
        let row = changed_row(SharedString::from(format!("chat.file.{i}.{j}")), f);
        let row = row.beside_text().on_click(move |_, w, cx| press(w, cx));
        row.right_click(move |_| {
            let open = open.clone();
            let menu = menu()
                .item(item("chat.file.diff", "Show the diff").on_click(move |w, cx| open(w, cx)))
                .item(
                    item("chat.file.rel", "Copy relative path")
                        .on_click(crate::util::copy_path(&rel)),
                );
            path_items(menu, Path::new(&abs), on_disk)
        })
    }
}

/// What would go back, for a person to say yes to.
fn plan_card(
    i: usize,
    id: &str,
    (plan, undoes): (&Restore, bool),
    online: bool,
    act: impl Fn(&'static str, String, RestoreAction) -> Button,
) -> impl IntoElement {
    let todo: Vec<&str> = (plan.changes.iter())
        .filter(|c| c.skip.is_none())
        .map(|c| c.path.as_str())
        .collect();
    let names = kit::fmt::named(&todo);
    let (yes, since, again) = match undoes {
        true => ("Put back", "restore", "restore again"),
        false => ("Restore", "turn", "undo this"),
    };
    let kept = plan.changes.iter().filter_map(|c| {
        let why = match c.skip {
            Some(Skip::Edited) => format!("stays: changed since the {since}"),
            Some(Skip::Ignored) => "stays: ignored now, no copy to undo with".into(),
            Some(Skip::Submodule) => "stays: a submodule".into(),
            None if c.edited && !c.remove => format!("goes back over changes since the {since}"),
            None => return None,
        };
        Some(small(format!("{}: {why}", c.path)).dim().wraps())
    });
    let files = count_label(todo.len(), "file", "files");
    let title = match undoes {
        _ if todo.is_empty() => format!("Nothing to {}", yes.to_lowercase()),
        true => format!("Put the changes back in {files}?"),
        false => format!("Restore {files}?"),
    };
    ask(("chat.back.plan", i), title)
        .why(format!(
            "Ignored files and submodules stay as they are. You can {again}."
        ))
        .when(!names.is_empty(), |a| a.exactly(names))
        .children(kept.map(|line| div().px(space::SM).child(line)))
        .when(online && !todo.is_empty(), |a| {
            let confirm = RestoreAction::Confirm(id.to_owned());
            a.answer(act("chat.back.confirm", yes.into(), confirm).main())
        })
        .when(online, |a| {
            let cancel = RestoreAction::Cancel(id.to_owned());
            a.answer(act("chat.back.cancel", "Cancel".into(), cancel).quiet())
        })
}

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use detached_core::docs::Need;
use detached_core::git::snapshot::Skip;
use detached_core::types::Side;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, FocusHandle, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
    relative,
};
use kernel::calls::ChatAction;
use kernel::doc::{DiffDoc, Doc, Location};
use kernel::session::{Back, Item, RestoreAction};
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::chat as size;
use ui::{self, space, text, theme};

use super::transcript::{FocusSpec, RowCtx, bind_focus};
use super::{At, ChatView};
use crate::files;
use crate::util::{folder_name, status_of};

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
                                    let reveal = (status_of(f) != ui::Status::Deleted).then(|| {
                                        PathBuf::from(ui::menu::checkout_path(repo, &f.path))
                                    });
                                    specs.push(FocusSpec {
                                        key: format!("chat.file.focus.{session_id:?}.{}.{k}", at.1),
                                        tab: true,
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
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let &(session, _) = feed.get(from)?;
        let chat = self.session.read(cx);
        let peek = |j: usize| {
            let &at = feed.get(j)?;
            Some((at, chat.sessions.get(at.0)?.read(cx).items.get(at.1)?))
        };
        let muted = theme(cx).muted;
        let mut i = from;
        let mut changes = Vec::new();
        while let Some((at, item)) = peek(i).filter(|(at, _)| at.0 == session) {
            match item {
                Item::Changes { .. } => changes.push(self.changes(i, at, item, ctx, cx)),
                Item::Docs { .. } => {}
                _ => break,
            }
            i += 1;
        }
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_w_0()
            .gap(size::GAP);
        let mut separator = false;
        if let Some((at, item @ Item::End { .. })) = peek(i).filter(|(at, _)| at.0 == session) {
            row = row.child(self.item(i, (at, item), false, ctx, window, cx));
            separator = true;
        }
        let mut details = Vec::new();
        for (summary, detail) in changes {
            row = row
                .when(separator, |row| {
                    row.child(div().text_color(muted).child("·"))
                })
                .child(summary);
            separator = true;
            details.extend(detail);
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(space::XS)
                .child(row)
                .children(details)
                .into_any_element(),
        )
    }

    /// The docs whose covered files the turn changed, each opening on a click, and a button that
    /// asks the session to update them.
    pub(super) fn docs(&self, i: usize, repo: &str, needs: &[Need], cx: &App) -> AnyElement {
        let t = theme(cx);
        let label = needs.iter().map(|n| format!("`{}` {}", n.doc, n.section));
        let label = format!("Docs may need: {}", label.collect::<Vec<_>>().join(", "));
        let local = !self.session.read(cx).is_mirror();
        let docs = needs.iter().enumerate().map(|(j, n)| {
            let loc = Location {
                repo: repo.into(),
                rev: None,
                path: n.doc.clone(),
                line: None,
                doc: None,
            };
            let text = SharedString::from(format!("{} {}", n.doc, n.section));
            let tip = text.clone();
            div()
                .id(SharedString::from(format!("chat.docs.{i}.{j}")))
                .min_w_0()
                .max_w_full()
                .truncate()
                .font_family(theme::mono(cx))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .when(local, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.text_color(t.fg))
                        .on_hint_click(move |_, _, cx| kernel::nav::open(cx, loc.clone()))
                })
                .child(text)
        });
        let prompt = kernel::docs::prompt(repo, needs);
        let chat = self.session.clone();
        let busy = chat.read(cx).busy(cx);
        let ask = local.then(|| {
            let b = ui::button(("chat.docs.ask", i), "Ask to update them", cx)
                .role(Role::Button)
                .when(!busy, |b| {
                    b.on_hint_click(move |_, _, cx| {
                        chat.update(cx, |c, cx| c.send(prompt.clone(), cx));
                    })
                })
                .when(busy, |b| b.opacity(0.5).cursor_default());
            ui::disabled(b, busy).test_support()
        });
        self.row(i, label)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::SM)
            .text_size(text::small())
            .text_color(t.muted)
            .child("Docs may need:")
            .children(docs)
            .children(ask)
            .into_any_element()
    }

    fn changes(
        &self,
        i: usize,
        at: At,
        item: &Item,
        ctx: &RowCtx,
        cx: &App,
    ) -> (AnyElement, Option<AnyElement>) {
        let Item::Changes {
            id: change,
            repo,
            start,
            end,
            files,
            back,
        } = item
        else {
            unreachable!()
        };
        let t = theme(cx);
        let chat = self.session.read(cx);
        let busy = chat.busy(cx);
        let online = crate::chat::connected(chat, cx);
        let scope = chat.scope().clone();
        let local = scope.is_local();
        let session = chat.sessions[at.0].entity_id();
        let entry = chat.sessions[at.0].read(cx).entry_id().to_owned();
        let workset = chat
            .owner()
            .map_or(detached_core::sessions::MAIN, |(_, id)| id)
            .to_owned();
        let n = files.len();
        let mut title = match n {
            1 => "1 file changed".to_string(),
            _ => format!("{n} files changed"),
        };
        if chat.repo != *repo {
            title += &format!(" in {}", Workspace::get(cx).name_of(repo));
        }
        let expanded = self.changed_files.contains(&at);
        let mono = theme::mono(cx);
        let expanded_rows: Vec<_> = if expanded {
            files
                .iter()
                .enumerate()
                .map(|(j, f)| {
                    let st = status_of(f);
                    let doc = Doc::Diff(DiffDoc {
                        repo: repo.to_string(),
                        path: f.path.clone(),
                        orig_path: f.orig_path.clone(),
                        left: Side::Rev { rev: start.into() },
                        right: Side::Rev { rev: end.into() },
                    });
                    let rel = f.path.clone();
                    let abs = ui::menu::checkout_path(repo, &f.path);
                    let abs_path = PathBuf::from(&abs);
                    let row_focus = ctx
                        .focus
                        .get(&format!("chat.file.focus.{session:?}.{}.{j}", at.1))
                        .cloned();
                    let open_doc = {
                        let (scope, workset, doc) = (scope.clone(), workset.clone(), doc.clone());
                        Rc::new(move |w: &mut Window, cx: &mut App| {
                            if Workspace::get(cx).scope().id() == &scope
                                && Workspace::get(cx).session_id() == workset
                            {
                                crate::dock::open_beside(doc.clone(), false, false, w, cx);
                                if Workspace::get(cx).shown() == Some(&doc) {
                                    let (tabs, active) = crate::dock::focused_tabs(cx);
                                    if let Some((tab, _)) = tabs.get(active) {
                                        crate::dock::select_tab(*tab, w, cx);
                                    }
                                }
                            }
                        })
                    };
                    let menu_open = open_doc.clone();
                    let dir = f.path.rsplit_once('/').map(|(dir, _)| dir.to_string());
                    let path_tip = SharedString::from(f.path.clone());
                    ui::row(SharedString::from(format!("chat.file.{i}.{j}")), false, cx)
                        .test_support()
                        .relative()
                        .when_some(row_focus, |d, f| {
                            let click_focus = f.clone();
                            d.track_focus(&f)
                                .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                                .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                                    if !w.default_prevented() {
                                        w.focus(&click_focus, cx);
                                    }
                                })
                        })
                        .aria_label(path_tip.clone())
                        .tooltip(move |window, cx| Tooltip::new(path_tip.clone()).build(window, cx))
                        .h(size::status())
                        .gap(space::SM)
                        .on_hint_click(move |_, w, cx| open_doc(w, cx))
                        .on_context_menu(move |_| {
                            let mut menu = ui::Menu::default().item("Show Diff", {
                                let open = menu_open.clone();
                                move |w, cx| open(w, cx)
                            });
                            if local && st != ui::Status::Deleted {
                                menu = menu.item(
                                    files::REVEAL_LABEL,
                                    files::reveal_menu_item(abs_path.clone()),
                                );
                            }
                            menu.separator()
                                .item("Copy Relative Path", ui::menu::copy_path(&rel))
                                .item("Copy Absolute Path", ui::menu::copy_path(&abs))
                        })
                        .child(ui::status(st, cx))
                        .child(
                            div()
                                .id(SharedString::from(format!("chat.file.name.{i}.{j}")))
                                .test_support()
                                .flex_shrink(1.)
                                .when(dir.is_some(), |d| d.max_w(relative(0.65)))
                                .min_w_0()
                                .truncate()
                                .font_family(mono.clone())
                                .text_color(t.fg)
                                .child(folder_name(&f.path).to_string()),
                        )
                        .children(dir.map(|d| {
                            div()
                                .id(SharedString::from(format!("chat.file.dir.{i}.{j}")))
                                .test_support()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(d)
                        }))
                })
                .collect()
        } else {
            Vec::new()
        };
        let button = |id: &'static str, label: String, action: RestoreAction| {
            let (session, entry, change) = (self.session.clone(), entry.clone(), change.clone());
            let button = match id {
                "chat.back.confirm" => ui::primary_button((id, i), label, cx),
                "chat.back.cancel" => ui::button((id, i), label, cx),
                _ => ui::icon_button((id, i), label, cx),
            }
            .h(size::status())
            .role(Role::Button)
            .when(!busy, |b| {
                b.on_hint_click(move |_, _, cx| {
                    crate::chat::command(
                        &session,
                        ChatAction::Restore {
                            entry: entry.clone(),
                            change: change.clone(),
                            action: action.clone(),
                        },
                        cx,
                    );
                })
            })
            .when(busy, |b| b.opacity(0.5).cursor_default());
            ui::disabled(button, busy).test_support()
        };
        let restore = |label: &'static str| {
            online
                .then(|| button("chat.back", label.into(), RestoreAction::Plan).into_any_element())
        };
        let (state, action, detail) = match back {
            Back::Idle => ("", restore("Restore…"), None),
            Back::Failed(e) => (
                "failed",
                restore("Restore…"),
                Some(format!("Cannot go back: {e}").into_any_element()),
            ),
            Back::Working => (
                "working",
                Some(ui::icon_slot(ui::spinner(t.accent)).into_any_element()),
                None,
            ),
            Back::Planned { id, plan } => {
                let todo: Vec<&str> = (plan.changes.iter())
                    .filter(|c| c.skip.is_none())
                    .map(|c| c.path.as_str())
                    .collect();
                let mut said = todo[..todo.len().min(3)].join(", ");
                if todo.len() > 3 {
                    said += &format!(" +{} more", todo.len() - 3);
                }
                let kept = plan.changes.iter().filter_map(|c| {
                    let why = match c.skip {
                        Some(Skip::Edited) => "kept: changed since the turn",
                        Some(Skip::Ignored) => "kept: ignored now, no copy to undo with",
                        Some(Skip::Submodule) => "kept: a submodule",
                        None if c.edited && !c.remove => {
                            "restored, over changes made since the turn"
                        }
                        None => return None,
                    };
                    Some(div().child(format!("{}: {why}", c.path)))
                });
                let confirm = (!todo.is_empty()).then(|| {
                    let label = match todo.len() {
                        1 => "Restore 1 file".to_string(),
                        n => format!("Restore {n} files"),
                    };
                    button(
                        "chat.back.confirm",
                        label,
                        RestoreAction::Confirm(id.clone()),
                    )
                });
                let ask = online.then(|| {
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(size::GAP)
                        .pt(space::XS)
                        .child(div().text_color(t.fg).child("Restore files?"))
                        .child(button(
                            "chat.back.cancel",
                            "Cancel".into(),
                            RestoreAction::Cancel(id.clone()),
                        ))
                        .children(confirm)
                });
                let plan = div()
                    .id(("chat.back.plan", i))
                    .test_support()
                    .role(Role::Group)
                    .aria_label("Confirm restore")
                    .flex()
                    .flex_col()
                    .gap(space::XXS)
                    .when(!said.is_empty(), |d| d.child(said))
                    .children(kept)
                    .child("Ignored files and submodules are not covered. You can undo this.")
                    .children(ask);
                ("planned", None, Some(plan.into_any_element()))
            }
            Back::Done { .. } => ("restored", restore("Undo restore…"), None),
        };
        let me = self.me.clone();
        let count = ui::titled(
            ui::icon_button(
                ("chat.files", i),
                div().min_w_0().truncate().child(title.clone()),
                cx,
            )
            .flex_initial()
            .min_w_0()
            .overflow_hidden()
            .h(size::status()),
            format!("{title} — Edits anyone made in this folder during the turn show here too."),
        )
        .aria_label(SharedString::from(title.clone()))
        .aria_expanded(expanded)
        .test_support()
        .on_hint_click(move |_, _, cx| {
            me.update(cx, |this, cx| {
                if !this.changed_files.remove(&at) {
                    this.changed_files.insert(at);
                }
                cx.notify();
            })
            .ok();
        });
        let summary = div()
            .id(("chat.item", i))
            .test_support()
            .aria_label(SharedString::from(
                format!("{title} {state}").trim_end().to_string(),
            ))
            .flex()
            .min_w_0()
            .max_w_full()
            .items_center()
            .text_size(text::small())
            .text_color(t.muted)
            .child(count)
            .when(matches!(back, Back::Done { .. }), |d| {
                d.child(div().flex_none().child("· Restored"))
            })
            .when(action.is_some(), |d| d.child(div().flex_none().child("·")))
            .children(action);
        let below = (expanded || detail.is_some()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(space::XXS)
                .text_size(text::small())
                .text_color(t.muted)
                .when(expanded, |b| b.children(expanded_rows))
                .children(detail)
                .into_any_element()
        });
        (summary.into_any_element(), below)
    }
}

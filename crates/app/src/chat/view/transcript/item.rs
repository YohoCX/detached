mod act;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use detached_core::backend::{Chip, Tool};
use gpui_kit::{
    AnyElement, App, ClipboardItem, ElementId, EntityId, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, SharedString, Styled, WeakEntity, Window, canvas, div,
    prelude::FluentBuilder, relative,
};
use kernel::chat::Chat;
use kernel::doc::Location;
use kernel::session::Item;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::{Menu, asks, context_menu, item, menu, show_menu};
use kit::patterns::{happened, held};
use kit::tokens::{prose, space, width};

use super::super::ask::Asked;
use super::super::format::resolve_file;
use super::super::layout::path_items;
use super::super::{At, ChatView};
use super::RowCtx;
use super::said::{Ended, answer_text};
use crate::files;
use crate::shell::popups::{QuickLookItem, open_quick_look};
use act::act_text;

#[derive(Clone, Copy)]
struct ItemPos {
    i: usize,
    at: At,
    session: EntityId,
}

impl ChatView {
    pub(in crate::chat::view) fn item(
        &self,
        i: usize,
        (at, item): (At, &Item),
        ctx: &RowCtx,
        cx: &App,
    ) -> AnyElement {
        let pos = ItemPos {
            i,
            at,
            session: self.session.read(cx).sessions[at.0].entity_id(),
        };
        let line = |text: String, tone: Tone| {
            happened(("chat.item", i), text)
                .tone(tone)
                .into_any_element()
        };
        if let Some(own) = item.own_line() {
            return line(own.into(), Tone::Faint);
        }
        match item {
            Item::User(text) => self.mine(i, at, text.clone(), cx),
            Item::Text(text) => self.text_item(pos, text, cx),
            Item::Thought(text) => self.thought_step(i, at, text, cx),
            Item::Tool(tool) if tool.status.as_deref() == Some("denied") => {
                self.denied_step(i, tool)
            }
            Item::Tool(tool) => self.tool_step(i, at, tool, ctx, cx),
            Item::End { .. } | Item::PastTurn(_) => {
                Ended::of(item).map_or_else(|| div().into_any_element(), |e| self.end(i, at, e, cx))
            }
            Item::Ask { .. } => match Asked::of(item) {
                Some(asked) => self.ask(i, asked, ctx, cx),
                None => div().into_any_element(),
            },
            Item::Changes { .. } | Item::Docs { .. } | Item::Woken => unreachable!(),
            Item::Note(text) => self.note(i, at, text, cx),
            Item::Error(text) => self.failure(i, at, text, cx),
            Item::Attached(chips) => self.attached_item(pos, chips, ctx, cx),
            Item::Act(act) => line(act_text(act, cx), Tone::Faint),
        }
    }

    fn text_item(&self, pos: ItemPos, text: &str, cx: &App) -> AnyElement {
        let (label, md, body) = match self.texts.get(&(pos.session, pos.at.1)) {
            Some(entry) => (
                entry.source.clone(),
                Some(entry.md.clone()),
                entry.md.clone().into_any_element(),
            ),
            None => {
                let source = SharedString::from(text.to_owned());
                let body = div().max_w(width::chat()).child(source.clone());
                (source, None, body.into_any_element())
            }
        };
        let chat = self.session.downgrade();
        let (click_part, click_chat, click_md) = (label.clone(), chat.clone(), md.clone());
        let mut row = self
            .row(pos.i, label.clone())
            .text_size(prose::body())
            .line_height(relative(prose::LEADING))
            .text_color(kit::colors(cx).t1)
            .on_mouse_up(MouseButton::Right, move |e, window, cx| {
                let handled = click_md
                    .as_ref()
                    .is_some_and(|md| md.update(cx, |m, _| m.took_link_menu(e.position)));
                if !handled {
                    cx.stop_propagation();
                    show_menu(
                        copy_menu(click_part.clone(), click_chat.clone(), pos.at),
                        e.position,
                        window,
                        cx,
                    );
                }
            })
            .child(body);
        if let Some(md) = md {
            let folder = PathBuf::from(&self.session.read(cx).repo);
            let scope_id = self.session.read(cx).scope().clone();
            let bounds = Rc::new(std::cell::Cell::new(gpui_kit::Bounds::<Pixels>::default()));
            let record = bounds.clone();
            row = row
                .relative()
                .on_key_down(move |e, window, cx| {
                    if asks(e) {
                        let b = bounds.get();
                        let at = gpui_kit::point(b.left() + space::MD, b.bottom());
                        let menu = files::first_agent_file_link(md.read(cx).links())
                            .and_then(|url| {
                                let scope = Workspace::get(cx).scope_in(&scope_id).cloned()?;
                                files::agent_link_menu(
                                    scope,
                                    folder.clone(),
                                    None,
                                    true,
                                    url.to_owned(),
                                    cx,
                                )
                            })
                            .unwrap_or_else(|| copy_menu(label.clone(), chat.clone(), pos.at));
                        show_menu(menu, at, window, cx);
                        cx.stop_propagation();
                    }
                })
                .child(
                    canvas(move |b, _, _| record.set(b), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                );
        }
        row.into_any_element()
    }

    /// The files that went with a message, under it.
    fn attached_item(&self, pos: ItemPos, chips: &[Chip], ctx: &RowCtx, cx: &App) -> AnyElement {
        let local = self.session.read(cx).scope().is_local();
        let names: Vec<_> = chips.iter().map(|c| c.name.as_str()).collect();
        let looks: Rc<Vec<_>> = Rc::new(
            (chips.iter())
                .filter_map(|c| {
                    Some(QuickLookItem::Loose {
                        name: c.name.clone(),
                        path: c.saved.as_ref()?.display().to_string(),
                    })
                })
                .collect(),
        );
        let saved = chips.iter().scan(0, |next, c| {
            let at = *next;
            *next += usize::from(c.saved.is_some());
            Some(at)
        });
        let tags = chips.iter().zip(saved).enumerate().map(|(j, (c, look))| {
            let Some(path) = c.saved.clone() else {
                let id = format!("chat.attachment.{}.{j}", pos.i);
                return held(SharedString::from(id), c.name.clone()).into_any_element();
            };
            let focus = format!("chat.attachment.focus.{:?}.{}.{j}", pos.session, pos.at.1);
            let show = {
                let looks = looks.clone();
                Rc::new(move |w: &mut Window, cx: &mut App| {
                    open_quick_look(looks.to_vec(), look, None, w, cx)
                })
            };
            let press = show.clone();
            let id = SharedString::from(format!("chat.attachment.{}", c.name));
            let tag = held(id.clone(), c.name.clone())
                .tip(c.name.clone())
                .on_click(move |_, w, cx| press(w, cx));
            let menu = context_menu((ElementId::from(id), "menu"), tag, move |_| {
                let show = show.clone();
                let menu =
                    menu().item(item("chat.look", "Quick Look").on_click(move |w, cx| show(w, cx)));
                path_items(menu, &path, local)
            });
            div()
                .when_some(ctx.focus.get(&focus), |d, focus| d.track_focus(focus))
                .relative()
                .child(menu)
                .into_any_element()
        });
        self.row(pos.i, format!("Attached: {}", names.join(", ")))
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(space::XS)
            .children(tags)
            .into_any_element()
    }

    /// The file a file tool worked on, resolved across all repos in the session.
    pub(in crate::chat::view) fn file_of(&self, tool: &Tool, cx: &App) -> Option<Location> {
        let chat = self.session.read(cx);
        if chat.is_mirror() && !crate::chat::connected(chat, cx) {
            return None;
        }
        let (raw, allow_relative) = tool.file_path()?;
        let repos = chat_repos(chat, cx);
        resolve_file(&repos, &chat.repo, raw, allow_relative)
    }
}

fn copy_menu(part: SharedString, chat: WeakEntity<Chat>, at: At) -> Menu {
    menu()
        .item(
            item("chat.copyPart", "Copy this part").on_click(move |_, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(part.to_string()));
            }),
        )
        .item(
            item("chat.copyAnswer", "Copy the answer").on_click(move |_, cx| {
                let Some(chat) = chat.upgrade() else { return };
                let Some(session) = chat.read(cx).sessions.get(at.0) else {
                    return;
                };
                let session = session.read(cx);
                if at.1 >= session.items.len() {
                    return;
                }
                let answer = answer_text(session, at.1);
                cx.write_to_clipboard(ClipboardItem::new_string(answer));
            }),
        )
}

fn chat_repos(chat: &Chat, cx: &App) -> Vec<String> {
    let mut repos = Vec::new();
    let mut push = |p: String| {
        if !repos.iter().any(|r| r == &p) {
            repos.push(p);
        }
    };
    for r in &chat.checkouts {
        push(r.path.clone());
    }
    if let Some(s) = chat.current() {
        for r in s.read(cx).repos(cx) {
            push(r);
        }
    }
    let w = Workspace::get(cx);
    if w.scope().id() == chat.scope()
        && chat
            .owner()
            .is_none_or(|(ws, id)| w.id() == Some(ws) && w.session_id() == id)
    {
        for r in w.session_repos() {
            push(r.path.clone());
        }
    }
    push(chat.repo.clone());
    repos
}

pub(in crate::chat::view) fn chat_scoped_repos(chat: &Chat, cx: &App) -> Vec<String> {
    let mut all = Vec::new();
    let mut push = |p: String| {
        if !all.iter().any(|r| r == &p) {
            all.push(p);
        }
    };
    let w = Workspace::get(cx);
    let live = w.scope().id() == chat.scope()
        && chat
            .owner()
            .is_none_or(|(ws, id)| w.id() == Some(ws) && w.session_id() == id);
    if live {
        for r in w.session_repos() {
            push(r.path.clone());
        }
    } else if let Some(s) = chat.current() {
        let repos = s.read(cx).repos(cx);
        return if repos.is_empty() {
            vec![chat.repo.clone()]
        } else {
            repos
        };
    } else {
        for r in &chat.checkouts {
            push(r.path.clone());
        }
    }
    drop(push);
    let session_chat = chat.all_repos
        || chat.current().map_or_else(
            || {
                chat.owner().is_some_and(|(ws, id)| {
                    id != detached_core::sessions::MAIN
                        && (detached_core::sessions::chat_owner(kernel::core(cx), &chat.repo)
                            == Some((ws, id))
                            || (chat.is_mirror() && !all.iter().any(|r| r == &chat.repo)))
                })
            },
            |s| {
                let spec = &s.read(cx).spec;
                spec.session_chat || !spec.session_repos.is_empty()
            },
        );
    if session_chat {
        return if all.is_empty() {
            vec![chat.repo.clone()]
        } else {
            all
        };
    }
    if all.iter().any(|r| r == &chat.repo) {
        return vec![chat.repo.clone()];
    }
    let folder = Path::new(&chat.repo);
    let inside: Vec<String> = all
        .into_iter()
        .filter(|r| Path::new(r).starts_with(folder))
        .collect();
    if inside.is_empty() {
        vec![chat.repo.clone()]
    } else {
        inside
    }
}

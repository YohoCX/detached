//! Individual palette row rendering and path/checkout formatting.

use std::path::{Component, Path, PathBuf};

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    BoxShadow, Context, FontWeight, InteractiveElement, IntoElement, MouseMoveEvent, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::history;
use super::items::{chat_role, session_name};
use super::{Item, Palette, ROW, Row, close};
use crate::actions;
use crate::dock::RecentTab;
use crate::keymap;
use ui::key_hints::HintClick;
use ui::{self, Icon, radius, space, text, theme};

impl Palette {
    pub(super) fn row(
        &self,
        i: usize,
        row: &Row,
        mixed_history_roles: Option<bool>,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let t = theme(cx);
        if let Item::SectionHeader(title) = &row.item {
            return div()
                .id(("palette.group", i))
                .test_support()
                .aria_label(title.clone())
                .w_full()
                .h(theme::scale(ROW))
                .px(space::MD)
                .flex()
                .items_center()
                .when(i > 0, |d| d.border_t_1().border_color(t.line))
                .text_size(text::small())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.muted)
                .child(title.clone())
                .into_any_element();
        }
        let chat_row = matches!(
            row.item,
            Item::Chat(..)
                | Item::Recent(RecentTab {
                    doc: Doc::Chat { .. },
                    ..
                })
        );
        let label = if chat_row {
            row.item
                .text()
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned()
        } else {
            row.item.text().to_owned()
        };
        let (detail, off) = match &row.item {
            Item::File(l) => {
                let name = Workspace::get(cx).name_of(&l.repo);
                let at = |rev| format!("{name} @ {rev}");
                (l.rev.as_ref().map_or(name.to_string(), at), false)
            }
            Item::Branch { .. } => ("Checkout".to_string(), false),
            Item::Checkout { name, path } => {
                let home = Workspace::get(cx)
                    .scope()
                    .id()
                    .is_local()
                    .then(std::env::home_dir)
                    .flatten();
                (checkout_detail(name, path, home.as_deref()), false)
            }
            Item::Session(..) => ("Session".to_string(), false),
            Item::Archived(..) => ("Archived · Resume".to_string(), false),
            Item::Tab(..) => ("Tab".to_string(), false),
            Item::Chat(_, owner, chat) => (
                match mixed_history_roles {
                    Some(false) => String::new(),
                    Some(true) => chat_role(chat).into(),
                    None => owner.clone(),
                },
                false,
            ),
            Item::Recent(tab) => (session_name(&tab.session, Workspace::get(cx)).into(), false),
            Item::Waiting(..) => ("Needs you".to_string(), false),
            Item::NewSession { .. } => (String::new(), false),
            Item::Action(a, off) => (
                keymap::chord_for_context(a.id, self.from_terminal, cx),
                off.is_some(),
            ),
            Item::ExternalDoc(hit) => (hit.collection.clone().unwrap_or_default(), false),
            Item::SectionHeader(_) => (String::new(), false),
            Item::DockApp { action, .. } => (
                action
                    .filter(|id| {
                        !matches!(
                            *id,
                            "panel.mergeRequests"
                                | "panel.pipelines"
                                | "panel.council"
                                | "panel.docs"
                                | "panel.events"
                        )
                    })
                    .map(|id| keymap::chord_for_context(id, self.from_terminal, cx))
                    .filter(|c| !c.is_empty())
                    .unwrap_or_else(|| "App tab".into()),
                false,
            ),
        };
        let on = i == self.sel;
        let ring = BoxShadow::new(px(0.), px(0.), t.selected_ring)
            .spread_radius(px(1.))
            .inset();
        let name = |s: &str, hits: &[usize]| {
            div()
                .whitespace_nowrap()
                .font_weight(FontWeight::MEDIUM)
                .child(ui::highlighted(s.to_string(), hits, cx))
        };
        let icon = |i: Icon| {
            div()
                .flex()
                .flex_none()
                .text_color(t.muted)
                .child(i.size(theme::control::ICON))
        };
        let small = div()
            .id(("palette.row.detail", i))
            .test_support()
            .min_w_0()
            .max_w(gpui_kit::relative(0.4))
            .truncate()
            .when(chat_row, |s| s.text_ellipsis_middle())
            .when(detail.is_empty(), |s| s.hidden())
            .text_size(text::small())
            .text_color(t.muted);
        let jump = (i < 9
            && matches!(row.item, Item::Waiting(..) | Item::Recent(_))
            && self.input.read(cx).value().trim().is_empty())
        .then(|| {
            let prefix = if cx.platform_info().is_mac() {
                "⌘"
            } else {
                "Ctrl+"
            };
            ui::kbd(format!("{prefix}{}", i + 1), cx).text_color(t.muted)
        });
        let off_reason = match &row.item {
            Item::Action(_, reason) => *reason,
            _ => None,
        };
        let item = row.item.clone();
        let base = div()
            .id(("palette.row", i))
            .map(|d| {
                if chat_row {
                    ui::titled(d, label.clone())
                } else {
                    d.aria_label(label.clone())
                }
            })
            .role(Role::ListBoxOption)
            .aria_description(match off_reason {
                Some(reason) if reason == actions::UNAVAILABLE => {
                    "Unavailable in this view. Open the area where this command applies."
                        .to_string()
                }
                Some(reason) => reason.to_string(),
                None => detail.clone(),
            })
            .aria_selected(on)
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(space::MD)
            .h(theme::scale(ROW))
            .px(space::MD)
            .rounded(radius::ITEM)
            .when(on, |r| r.bg(t.popover_selected).shadow(vec![ring]))
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                if this.mouse.replace(e.position) != Some(e.position) && this.sel != i {
                    this.sel = i;
                    this.history_selection = None;
                    cx.notify();
                }
            }))
            .on_hint_click(cx.listener(move |this, _, window, cx| {
                if matches!(&item, Item::Action(_, Some(_))) {
                    this.sel = i;
                }
                this.choose_item(item.clone(), window, cx);
            }));
        let scoped = self.in_chat_history(cx);
        let base = match &row.item {
            Item::Chat(_, _, chat) if scoped => {
                let key = history::ChatKey::new(chat, cx);
                base.on_aux_click(cx.listener(
                    move |this, event: &gpui_kit::ClickEvent, window, cx| {
                        if event.is_secondary() {
                            this.open_history_actions(&key, false, window, cx);
                            cx.stop_propagation();
                        }
                    },
                ))
            }
            Item::Chat(_, _, chat) => {
                let chat = chat.clone();
                base.on_aux_click(cx.listener(
                    move |this, event: &gpui_kit::ClickEvent, window, cx| {
                        if event.is_secondary() {
                            this.return_focus = None;
                            close(cx);
                            chat.menu(cx).show(event.position(), window, cx);
                        }
                    },
                ))
            }
            _ => base,
        };
        let row = match &row.item {
            Item::File(_) => {
                let [(file, file_hits), (dir, dir_hits)] = split(&label, &row.indices);
                base.child(icon(Icon::File))
                    .child(
                        name(file, &file_hits)
                            .max_w(gpui_kit::relative(0.55))
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(ui::highlighted(dir.to_string(), &dir_hits, cx)),
                    )
                    .child(small.child(detail))
            }
            Item::Branch { .. }
            | Item::Session(..)
            | Item::Archived(..)
            | Item::Tab(..)
            | Item::Chat(..)
            | Item::Recent(_)
            | Item::NewSession { .. } => {
                let branch_chip = match &row.item {
                    Item::Branch { repo, .. } => {
                        let w = Workspace::get(cx);
                        (w.session_repos().len() > 1).then(|| w.name_of(repo).to_owned())
                    }
                    _ => None,
                };
                base.child(icon(match &row.item {
                    Item::Session(id, _) if id == detached_core::sessions::MAIN => Icon::Home,
                    Item::Session(..) => Icon::Folder,
                    Item::Archived(..) => Icon::Archive,
                    Item::Chat(..) => Icon::Chat,
                    Item::Recent(tab) if matches!(tab.doc, Doc::Chat { .. }) => Icon::Chat,
                    Item::Recent(tab) if matches!(tab.doc, Doc::Terminal { .. }) => Icon::Terminal,
                    Item::Recent(_) => Icon::PanelBottom,
                    Item::Tab(..) => Icon::File,
                    Item::NewSession { .. } => Icon::Plus,
                    _ => Icon::Branch,
                }))
                .child(if chat_row {
                    ui::chat_title(&label, &row.indices, cx).flex_1()
                } else {
                    name(&label, &row.indices).flex_1().min_w_0().truncate()
                })
                .children(branch_chip.map(|r| ui::repo_chip(r, cx)))
                .child(small.child(detail))
                .children(jump)
                .when(scoped, |d| {
                    let Some(key) = row.item.chat_key(cx) else {
                        return d;
                    };
                    d.child(
                        ui::titled(
                            ui::icon_button(
                                ("palette.chat.actions", i),
                                Icon::More.size(theme::control::SMALL_ICON),
                                cx,
                            ),
                            format!("Actions for {label} (Shift+F10)"),
                        )
                        .test_support()
                        .tab_index(0)
                        .tab_stop(on)
                        .when(on, |b| b.track_focus(&self.history_action_focus))
                        .on_hint_click(cx.listener(
                            move |this, e: &gpui_kit::ClickEvent, window, cx| {
                                this.open_history_actions(&key, e.is_keyboard(), window, cx);
                                cx.stop_propagation();
                            },
                        )),
                    )
                })
            }
            Item::Waiting(_, entry) => base
                .child(ui::signal_dot(crate::waiting::label(entry, cx).2, cx))
                .child(name(&label, &row.indices).flex_1().min_w_0().truncate())
                .child(small.child(detail))
                .children(jump),
            Item::Checkout { path, .. } => {
                let full = SharedString::from(path.clone());
                base.tooltip(ui::tooltip::for_text(full))
                    .child(icon(Icon::Tree))
                    .child(
                        name(&label, &row.indices)
                            .max_w(gpui_kit::relative(0.55))
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        div()
                            .id(("palette.row.detail", i))
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(detail),
                    )
            }
            Item::ExternalDoc(hit) => {
                let attach_hit = hit.clone();
                base.child(icon(Icon::Book))
                    .child(name(&label, &row.indices).flex_1().min_w_0().truncate())
                    .child(small.child(detail))
                    .child(
                        ui::titled(
                            ui::icon_button(
                                ("palette.doc.attach", i),
                                Icon::Chat.size(theme::control::SMALL_ICON),
                                cx,
                            ),
                            "Attach to chat (Alt+Enter)",
                        )
                        .test_support()
                        .on_hint_click(cx.listener(
                            move |this, _, window, cx| {
                                this.attach_doc(attach_hit.clone(), window, cx);
                                cx.stop_propagation();
                            },
                        )),
                    )
            }
            Item::SectionHeader(_) => unreachable!(),
            Item::Action(..) | Item::DockApp { .. } => base
                .when_some(off_reason, |d, reason| {
                    d.tooltip(move |w, cx| Tooltip::new(reason).build(w, cx))
                })
                .child(div().flex_none().w(px(14.)))
                .child(
                    name(&label, &row.indices)
                        .id(("palette.row.title", i))
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(off, |d| d.text_color(t.muted)),
                )
                .when(!detail.is_empty(), |r| {
                    r.child(
                        ui::kbd(detail, cx)
                            .id(("palette.row.kbd", i))
                            .test_support()
                            .text_color(t.muted),
                    )
                }),
        };
        ui::disabled(row, off).test_support().into_any_element()
    }
}

/// Shortens a checkout path for the picker row, dropping a trailing copy of `name`.
pub(super) fn checkout_detail(name: &str, path: &str, home: Option<&Path>) -> String {
    let unix = std::path::MAIN_SEPARATOR == '/';
    let win = unix && path.contains('\\');
    let to_path = |s: &str| {
        if unix && s.contains('\\') {
            PathBuf::from(s.replace('\\', "/"))
        } else {
            PathBuf::from(s)
        }
    };
    let mut base = to_path(path);
    let name_path = to_path(name);
    let count = name_path.components().count();
    if count > 0
        && name_path
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        && base.ends_with(&name_path)
    {
        let mut popped = base.clone();
        if (0..count).all(|_| popped.pop()) && !popped.as_os_str().is_empty() {
            base = popped;
        }
    }
    let mut display = base.to_string_lossy().into_owned();
    if win {
        display = display.replace('/', "\\");
        if matches!(display.as_bytes(), [d, b':'] if d.is_ascii_alphabetic()) {
            display.push('\\');
        }
    }
    crate::util::shorten_path(&display, home)
}

/// The name after the last `/` and the folder up to it, each with its share of the char `indices`.
pub(super) fn split<'a>(path: &'a str, indices: &[usize]) -> [(&'a str, Vec<usize>); 2] {
    let at = path.rfind('/').map_or(0, |b| b + 1);
    let k = path[..at].chars().count();
    let name = indices.iter().filter(|&&i| i >= k).map(|i| i - k).collect();
    let dir = indices.iter().copied().filter(|&i| i < k).collect();
    [(&path[at..], name), (&path[..at], dir)]
}

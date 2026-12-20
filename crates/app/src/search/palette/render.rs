//! Modal dialog rendering and keyboard handling for the palette.

use std::ops::Range;

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{Enter, Escape, Input, MoveDown, MoveUp};
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, Modifiers,
    ParentElement, Render, Role, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder, px, uniform_list,
};
use kernel::workspace::Workspace;

use super::history;
use super::items::{chat_role, resolve_sel, session_name};
use super::{
    AttachExternalDoc, HandoverPlaces, Item, Mode, NextSection, Palette, PaletteMoveDown,
    PaletteMoveUp, PrevSection, ROW, Row, Search, close, hits,
};
use crate::actions;
use crate::keymap;
use crate::repos::{self, RepoScope};
use ui::key_hints::HintClick;
use ui::{self, Icon, radius, space, text, theme};

struct DialogParts {
    head: AnyElement,
    sections_bar: Option<AnyElement>,
    query: AnyElement,
    body: AnyElement,
    hint: Option<AnyElement>,
}

fn render_hint(hint: Option<&'static str>, cx: &App) -> Option<AnyElement> {
    let hint = hint?;
    let t = theme(cx);
    Some(
        div()
            .id("palette.hint")
            .test_support()
            .aria_label(hint)
            .flex()
            .flex_none()
            .items_center()
            .h(theme::control::height())
            .px(space::XL)
            .border_t_1()
            .border_color(t.line)
            .overflow_hidden()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(hint),
            )
            .into_any_element(),
    )
}

impl Palette {
    fn render_header(
        &self,
        mode: Mode,
        title: &str,
        repo_scope: &RepoScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let source = matches!(mode, Mode::File | Mode::Everywhere).then(|| {
            let active = if mode == Mode::Everywhere {
                RepoScope::All
            } else {
                repo_scope.clone()
            };
            let (repos, revision) = super::super::source(&active, cx);
            super::super::source_label(&repos, revision.as_deref(), cx)
        });
        let picker = (mode == Mode::File)
            .then(|| {
                let entity = cx.entity();
                repos::repo_picker(
                    "palette.repo",
                    repo_scope,
                    true,
                    move |next, window, cx| {
                        cx.global_mut::<Search>().scope = next;
                        entity.update(cx, |this, cx| {
                            this.input.update(cx, |s, cx| s.focus(window, cx));
                        });
                    },
                    window,
                    cx,
                )
            })
            .flatten();
        let has_source = source.is_some();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::MD)
            .pt(space::MD)
            .px(space::XL)
            .pb(space::XS)
            .child(
                div()
                    .map(|d| {
                        if has_source {
                            d.flex_none()
                        } else {
                            d.flex_1()
                        }
                    })
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_middle()
                    .text_size(text::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_owned()),
            )
            .when_some(source, |d, source| {
                let tip = SharedString::from(source.clone());
                d.child(
                    div()
                        .id("palette.source")
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .aria_label(source.clone())
                        .text_color(t.muted)
                        .text_size(text::small())
                        .tooltip(ui::tooltip::for_text(tip))
                        .child(source),
                )
            })
            .children(picker)
            .into_any_element()
    }

    fn render_sections_bar(
        &self,
        sections: &[(&'static str, Vec<Item>)],
        query_text: &str,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if sections.len() <= 1 {
            return None;
        }
        let t = theme(cx);
        Some(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(space::XS)
                .px(space::XL)
                .pb(space::SM)
                .children(sections.iter().enumerate().map(|(i, (title, items))| {
                    let active = i == self.section;
                    let count = hits(items, query_text).len();
                    div()
                        .id(("palette.section", i))
                        .test_support()
                        .role(Role::Tab)
                        .aria_label(*title)
                        .aria_selected(active)
                        .tab_index(0)
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::XS)
                        .px(space::MD)
                        .py(space::XS)
                        .rounded(radius::ITEM)
                        .text_size(text::small())
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .bg(if active { t.active_bg } else { t.card })
                        .text_color(if active { t.fg } else { t.muted })
                        .hover(|s| s.bg(t.hover).text_color(t.fg))
                        .on_hint_click(cx.listener(move |this, _, window, cx| {
                            this.section = i;
                            this.sel = 0;
                            this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                            this.search_ext_docs(cx);
                            this.input.update(cx, |s, cx| s.focus(window, cx));
                            cx.notify();
                        }))
                        .child(*title)
                        .child(
                            div()
                                .font_family(ui::theme::mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(count.to_string()),
                        )
                }))
                .into_any_element(),
        )
    }

    fn render_body(
        &self,
        mode: Mode,
        rows: Vec<Row>,
        scoped: bool,
        query_text: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let n = rows.len();
        if n == 0 {
            let query_empty = query_text.trim().is_empty();
            let empty = match (mode, query_empty) {
                (Mode::Everywhere, true) => "Search files, branches and actions",
                (Mode::File | Mode::Recent, true) => "No recent files",
                (Mode::Session, _) if self.mr.as_ref().is_some_and(|mr| mr.matches.is_none()) => {
                    "Looking up merge request…"
                }
                _ => "Nothing found",
            };
            return div()
                .id("palette.empty")
                .test_support()
                .aria_label(empty)
                .flex()
                .items_center()
                .gap(space::MD)
                .px(space::XL)
                .pt(space::LG)
                .pb(space::XXL)
                .text_color(t.muted)
                .child(Icon::Search.size(theme::control::ICON))
                .child(empty)
                .into_any_element();
        }
        let mixed_history_roles = scoped.then(|| {
            let mut roles = rows.iter().filter_map(|row| match &row.item {
                Item::Chat(_, _, chat) => Some(chat_role(chat)),
                _ => None,
            });
            let first = roles.next();
            roles.any(|role| Some(role) != first)
        });
        uniform_list(
            "palette.list",
            n,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .filter_map(|i| {
                        rows.get(i)
                            .map(|row| this.row(i, row, mixed_history_roles, cx))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .test_support()
        .flex_initial()
        .h((theme::scale(ROW) * n as f32 + space::MD).min(px(420.)))
        .min_h_0()
        .px(space::MD)
        .pb(space::MD)
        .into_any_element()
    }

    fn handover_places(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().to_string();
        let trigger = self.return_focus.take().and_then(|f| f.upgrade());
        close(cx);
        if let Some(trigger) = trigger {
            window.focus(&trigger, cx);
        }
        crate::repos::open_places_sessions(query, window, cx);
        cx.stop_propagation();
    }

    fn on_history_key(
        &mut self,
        event: &gpui_kit::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let button = self.history_action_focus.is_focused(window);
        if history::menu_key(event)
            && let Some(key) = self.history_selection.as_ref().map(|s| s.key.clone())
        {
            self.open_history_actions(&key, button, window, cx);
        } else if event.keystroke.key == "tab"
            && [Modifiers::default(), Modifiers::shift()].contains(&event.keystroke.modifiers)
        {
            if button || self.history_selection.is_none() {
                self.input.update(cx, |s, cx| s.focus(window, cx));
            } else {
                window.focus(&self.history_action_focus, cx);
            }
        } else if event.keystroke.key == "escape" {
            close(cx);
        } else {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    fn render_dialog(
        &self,
        mode: Mode,
        scoped: bool,
        has_sections: bool,
        title: String,
        parts: DialogParts,
        cx: &Context<Self>,
    ) -> AnyElement {
        // Yield ctrl-p to file.goto in Go to File / Recent Files on Linux/Windows.
        let ctrl_p_moves = !(matches!(mode, Mode::File | Mode::Recent)
            && keymap::keystroke_for("file.goto", cx).as_deref() == Some("ctrl-p"));
        let key_ctx = match (mode == Mode::Session && !scoped, has_sections, ctrl_p_moves) {
            (true, _, _) => "Palette PaletteCtrlP SessionPalette",
            (false, true, true) => "Palette PaletteCtrlP PaletteSections",
            (false, true, false) => "Palette PaletteSections",
            (false, false, true) => "Palette PaletteCtrlP",
            (false, false, false) => "Palette",
        };
        div()
            .id("palette")
            .key_context(key_ctx)
            .when(mode == Mode::Session && !scoped, |d| {
                d.on_action(cx.listener(|this, _: &HandoverPlaces, window, cx| {
                    this.handover_places(window, cx);
                }))
            })
            .on_action(cx.listener(|this, _: &PaletteMoveDown, w, cx| {
                this.step(1, w, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &PaletteMoveUp, w, cx| {
                this.step(-1, w, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &NextSection, w, cx| {
                this.step_section(1, w, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &PrevSection, w, cx| {
                this.step_section(-1, w, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &AttachExternalDoc, w, cx| {
                this.attach_selected_doc(w, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, jump: &actions::JumpRecent, w, cx| {
                this.choose(jump.0, w, cx);
                cx.stop_propagation();
            }))
            .on_modifiers_changed(cx.listener(
                |this, e: &gpui_kit::ModifiersChangedEvent, w, cx| {
                    if !e.modifiers.control && this.mode == Some(Mode::Tabs) {
                        this.choose(this.sel, w, cx);
                    }
                },
            ))
            .test_support()
            .role(Role::Dialog)
            .aria_label(title)
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .when(scoped, |d| {
                d.capture_key_down(cx.listener(Self::on_history_key))
            })
            .capture_action(cx.listener(|_, _: &Escape, _, cx| {
                close(cx);
                cx.stop_propagation();
            }))
            .on_key_down(|e: &gpui_kit::KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    close(cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                let sel = resolve_sel(&this.rows(window, cx), this.sel);
                this.choose(sel, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, w, cx| {
                this.step(-1, w, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, w, cx| {
                this.step(1, w, cx);
                cx.stop_propagation();
            }))
            .child(parts.head)
            .children(parts.sections_bar)
            .child(
                div()
                    .flex_none()
                    .pt(space::XS)
                    .px(space::MD)
                    .pb(space::SM)
                    .child(parts.query),
            )
            .child(parts.body)
            .children(parts.hint)
            .into_any_element()
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(mode) = self.mode else {
            return div();
        };
        let t = theme(cx);
        let repo_scope = cx.global::<Search>().scope.clone();
        let rows = self.rows(window, cx);
        self.sel = resolve_sel(&rows, self.sel);
        let scoped = self.in_chat_history(cx);
        if scoped {
            self.restore_history_selection(&rows, window, cx);
            if let Some(page) = &self.history_page
                && let Some(row) = rows.get(self.sel)
            {
                return self.history_dialog(page, row, window, cx);
            }
        }
        let title = match &cx.global::<Search>().chat_session {
            Some((_, id)) if scoped => {
                format!("Chat history · {}", session_name(id, Workspace::get(cx)))
            }
            _ => mode.title().to_owned(),
        };
        let hint = rows.get(self.sel).and_then(|r| match r.item {
            Item::Action(_, Some(reason)) => Some(reason),
            Item::ExternalDoc(_) => Some("Enter to open · Alt+Enter to attach to chat"),
            _ => None,
        });
        let query_text = self.input.read(cx).value();
        let sections = self.sections(window, cx);
        let has_sections = sections.len() > 1;
        let head = self.render_header(mode, &title, &repo_scope, window, cx);
        let sections_bar = self.render_sections_bar(&sections, &query_text, cx);
        // `Input::h` sizes only multi-line inputs.
        let query = Styled::h(
            Input::new(&self.input).id("palette.query"),
            theme::search::palette_query(),
        )
        .px(space::LG)
        .text_size(text::title())
        .rounded(radius::FIELD)
        .bg(t.input)
        .into_any_element();
        let body = self.render_body(mode, rows, scoped, &query_text, cx);
        let parts = DialogParts {
            head,
            sections_bar,
            query,
            body,
            hint: render_hint(hint, cx),
        };
        let dialog = self.render_dialog(mode, scoped, has_sections, title, parts, cx);
        ui::modal(
            px(680.).min(window.viewport_size().width * 0.9),
            0.12,
            radius::PALETTE,
            |_, cx| close(cx),
            dialog,
            None,
            window,
            cx,
        )
    }
}

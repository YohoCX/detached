use std::rc::Rc;

use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::input::{
    Enter as InputEnter, MoveDown as InputMoveDown, MoveLeft as InputMoveLeft,
    MoveRight as InputMoveRight, MoveUp as InputMoveUp,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder, relative, uniform_list,
};

use super::view::{ScreenView, printable_char};
use super::{
    Back, Drill, DrillKey, Enter, MoveDown, MoveUp, NextSection, OpenTab, Pick, PrevSection,
    Primary, QuickLook, RowMenu, StartFilter,
};
use crate::key_hints::HintClick;
use crate::overlay;
use crate::theme::{self, control, mono, radius, space, text, theme as active_theme};
use crate::{
    Icon, highlighted, icon_button, kbd, list_row, placeholder, quiet_button, signal_dot, titled,
};

fn footer_chip(
    id: SharedString,
    key_label: SharedString,
    label: &'static str,
    dimmed: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = active_theme(cx);
    quiet_button(id, "", cx)
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .px(space::SM)
        .gap(space::XS)
        .when(dimmed, |b| b.opacity(0.45))
        .on_hint_click(move |_, window, cx| on_click(window, cx))
        .child(kbd(key_label, cx))
        .child(
            div()
                .text_size(text::small())
                .text_color(if dimmed { t.muted } else { t.fg })
                .child(label),
        )
        .into_any_element()
}

impl Render for ScreenView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = active_theme(cx);
        let id = self.screen.id;
        let query = self.query(cx);
        let filter_focused = self.filter_focused(window, cx);
        let list_focused = self.list_focus.is_focused(window);
        let mac = cx.platform_info().is_mac();

        let mut counts = Vec::with_capacity(self.screen.sections.len());
        let mut active_rows = Vec::new();
        for i in 0..self.screen.sections.len() {
            let filtered = self.section_rows(i, &query, cx);
            counts.push(filtered.len());
            if i == self.section {
                active_rows = filtered;
            }
        }
        if active_rows.is_empty() {
            self.selected = 0;
        } else if self.selected >= active_rows.len() {
            self.selected = active_rows.len() - 1;
        }
        if !self.touched
            && active_rows
                .get(self.selected)
                .is_some_and(|r| r.row.group.is_some())
            && let Some(first) = active_rows.iter().position(|r| r.row.group.is_none())
        {
            self.selected = first;
        }
        let selected_ix = self.selected;
        let selected_row = active_rows.get(selected_ix).map(|f| &f.row);

        let can_back = overlay::of(window, cx).is_some_and(|o| o.read(cx).can_back());
        let back = can_back.then(|| {
            quiet_button("overlay.back", "← Back", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Back")
                .on_hint_click(|_, window, cx| overlay::back(window, cx))
        });
        let close = titled(
            icon_button("overlay.close", Icon::Close.size(control::ICON), cx),
            "Close",
        )
        .test_support()
        .on_hint_click(|_, window, cx| overlay::close(window, cx));

        let sections_bar = (self.screen.sections.len() > 1).then(|| {
            let section_prefix = SharedString::from(format!("{id}.section"));
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space::XS)
                .children(self.screen.sections.iter().enumerate().map(|(i, sec)| {
                    let active = i == self.section;
                    let count = counts.get(i).copied().unwrap_or(0);
                    let title = sec.title.clone();
                    div()
                        .id((section_prefix.clone(), i))
                        .test_support()
                        .role(Role::Tab)
                        .aria_label(title.clone())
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
                        .on_hint_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.set_section(i, cx);
                            let focus = this.initial_focus(cx);
                            window.focus(&focus, cx);
                        }))
                        .child(title)
                        .child(
                            div()
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(count.to_string()),
                        )
                }))
        });

        let refocus = self.initial_focus(cx);
        let header_extra = self
            .screen
            .header_extra
            .as_ref()
            .map(|f| f(&refocus, window, cx));
        let filter_id = SharedString::from(format!("{id}.filter"));
        let header = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(space::SM)
            .px(space::XL)
            .py(space::MD)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(space::MD)
                            .children(back)
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(self.screen.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(space::SM)
                            .children(header_extra)
                            .child(
                                div()
                                    .key_context("ScreenFilter")
                                    .w(theme::screen::filter_w())
                                    .child(crate::input(&self.filter, cx).id(filter_id)),
                            )
                            .child(close),
                    ),
            )
            .children(sections_bar)
            .child(crate::anchor(id));

        let has_detail = !self.screen.picker
            && (self.screen.detail.is_some() || self.screen.detail_empty.is_some());
        let detail_fixed = self.screen.detail_fixed;
        let detail_el = has_detail.then(|| {
            let content = match (selected_row, &self.screen.detail, &self.screen.detail_empty) {
                (Some(row), Some(render_detail), _) => render_detail(row, window, cx),
                (_, _, Some(render_empty)) => render_empty(window, cx),
                _ => placeholder(self.screen.empty.clone(), cx).into_any_element(),
            };
            let pane = div()
                .id(SharedString::from(format!("{id}.detail")))
                .test_support()
                .flex_1()
                .min_w_0()
                .min_h_0();
            if detail_fixed {
                pane.flex().flex_col().overflow_hidden().child(content)
            } else {
                pane.overflow_y_scroll().p(space::XL).child(content)
            }
        });

        let rows_rc = Rc::new(active_rows);
        let row_count = rows_rc.len();
        let row_prefix = SharedString::from(format!("{id}.row"));
        let is_picker = self.screen.picker;
        let row_h = theme::screen::row();
        let list_rows = rows_rc.clone();
        let list_body: AnyElement = if row_count == 0 {
            let msg = if query.trim().is_empty() {
                self.screen.empty.clone()
            } else {
                SharedString::from(format!("No matches for \"{query}\"."))
            };
            placeholder(msg, cx).into_any_element()
        } else {
            uniform_list(
                SharedString::from(format!("{id}.list")),
                row_count,
                cx.processor(move |_this, range: std::ops::Range<usize>, window, cx| {
                    let t = active_theme(cx);
                    range
                        .map(|i| {
                            let item = &list_rows[i];
                            let row = &item.row;
                            let sel = i == selected_ix;
                            let menu_fn = row.menu.clone();
                            let disabled = row.disabled;
                            let group = row.group;
                            let is_group = group.is_some();
                            let fg = if disabled { t.muted } else { t.fg };
                            let (label_size, label_weight) = if is_group {
                                (text::small(), FontWeight::SEMIBOLD)
                            } else {
                                (text::body(), FontWeight::MEDIUM)
                            };
                            let label_el: AnyElement = if item.indices.is_empty() {
                                div()
                                    .truncate()
                                    .text_size(label_size)
                                    .font_weight(label_weight)
                                    .text_color(fg)
                                    .child(row.label.clone())
                                    .into_any_element()
                            } else {
                                div()
                                    .truncate()
                                    .text_size(label_size)
                                    .font_weight(label_weight)
                                    .text_color(fg)
                                    .child(highlighted(row.label.clone(), &item.indices, cx))
                                    .into_any_element()
                            };
                            let el = list_row(
                                (row_prefix.clone(), i),
                                sel,
                                list_focused || filter_focused,
                                cx,
                            )
                            .role(Role::ListItem)
                            .aria_label(row.label.clone())
                            .when_some(group, |el, expanded| el.aria_expanded(expanded))
                            .when_some(row.detail.clone(), |el, d| el.aria_description(d))
                            .when_some(
                                row.signal.and_then(|_| row.signal_label.clone()),
                                |el, tip| el.tooltip(crate::tooltip::for_text(tip)),
                            )
                            .aria_selected(sel)
                            .h(row_h)
                            .mx(space::SM)
                            .when(disabled, |el| el.opacity(0.6))
                            .on_hint_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                                this.touched = true;
                                if is_picker
                                    || is_group
                                    || (this.selected == i && e.click_count() >= 2)
                                {
                                    this.run_open(i, window, cx);
                                } else {
                                    this.selected = i;
                                    window.focus(&this.list_focus, cx);
                                    cx.notify();
                                }
                            }))
                            .when_some(menu_fn, |el, build| {
                                el.on_aux_click(move |e, window, cx| {
                                    if e.is_secondary() {
                                        build(cx).show(e.position(), window, cx);
                                    }
                                })
                            })
                            .children(group.map(crate::tree::chevron))
                            .children(row.signal.map(|s| {
                                let dot = signal_dot(s, cx);
                                match row.signal_label.clone() {
                                    Some(label) => div()
                                        .id("signal")
                                        .test_support()
                                        .role(Role::Label)
                                        .aria_label(label)
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .child(dot)
                                        .into_any_element(),
                                    None => dot.into_any_element(),
                                }
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(space::SM)
                                    .overflow_hidden()
                                    .child(label_el)
                                    .when_some(row.badge.clone(), |d, badge| {
                                        d.child(badge(i, window, cx))
                                    })
                                    .when_some(row.detail.clone(), |d, detail| {
                                        d.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(text::small())
                                                .text_color(t.muted)
                                                .child(detail),
                                        )
                                    }),
                            )
                            .when_some(row.chord.clone(), |d, chord| d.child(kbd(chord, cx)))
                            .when_some(row.meta.clone(), |d, meta| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .font_family(mono(cx))
                                        .text_size(text::label())
                                        .text_color(t.muted)
                                        .child(meta.clone().test_text(meta)),
                                )
                            })
                            .when(
                                row.drill.is_some() && !disabled,
                                |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .text_color(t.muted)
                                            .child(Icon::Chevron.size(control::CHEVRON)),
                                    )
                                },
                            );
                            crate::disabled(el, disabled).test_support()
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .py(space::XS)
            .into_any_element()
        };

        let list_pane = div()
            .id(SharedString::from(format!("{id}.listPane")))
            .key_context("ScreenList")
            .track_focus(&self.list_focus)
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .map(|d| {
                if has_detail {
                    d.w(relative(theme::screen::LIST_FRAC))
                        .border_r_1()
                        .border_color(t.line)
                } else {
                    d.flex_1()
                }
            })
            .child(list_body);

        let body = div()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(list_pane)
            .children(detail_el);

        let mut chips: Vec<AnyElement> = Vec::new();
        let this = cx.weak_entity();
        if let Some(item) = rows_rc.get(selected_ix) {
            if !item.row.disabled && item.row.open.is_some() {
                let open_label = match item.row.group {
                    Some(true) => "Collapse",
                    Some(false) => "Expand",
                    None => self.screen.open_label.unwrap_or("Open"),
                };
                let me = this.clone();
                chips.push(footer_chip(
                    SharedString::from(format!("{id}.key.enter")),
                    "↵".into(),
                    open_label,
                    false,
                    move |window, cx| {
                        let _ = me.update(cx, |v, cx| v.run_open(selected_ix, window, cx));
                    },
                    cx,
                ));
            }
            if item.row.peek.is_some() {
                let me = this.clone();
                chips.push(footer_chip(
                    SharedString::from(format!("{id}.key.space")),
                    "Space".into(),
                    "Peek",
                    filter_focused,
                    move |window, cx| {
                        let _ = me.update(cx, |v, cx| v.run_peek(window, cx));
                    },
                    cx,
                ));
            }
            if !item.row.disabled && item.row.drill.is_some() {
                let me = this.clone();
                chips.push(footer_chip(
                    SharedString::from(format!("{id}.key.drill")),
                    "→".into(),
                    "Inspect",
                    false,
                    move |window, cx| {
                        let _ = me.update(cx, |v, cx| v.run_drill(window, cx));
                    },
                    cx,
                ));
            }
        }
        let active_section = self.section;
        for sk in &self.screen.keys {
            if sk.hidden || sk.section.is_some_and(|s| s != active_section) {
                continue;
            }
            let run = sk.run.clone();
            let rows = rows_rc.clone();
            let key = sk.key;
            let needs_row = sk.needs_row;
            let dimmed = filter_focused || (needs_row && rows_rc.get(selected_ix).is_none());
            chips.push(footer_chip(
                SharedString::from(format!("{id}.key.{key}")),
                key.into(),
                sk.label,
                dimmed,
                move |window, cx| {
                    let row = rows.get(selected_ix).map(|item| &item.row);
                    if !needs_row || row.is_some() {
                        run(row, window, cx);
                    }
                },
                cx,
            ));
        }
        if let Some((label, run)) = &self.screen.open_tab {
            let run = run.clone();
            let rows = rows_rc.clone();
            let chord = if mac { "⇧↵" } else { "Shift+Enter" };
            chips.push(footer_chip(
                SharedString::from(format!("{id}.key.openTab")),
                chord.into(),
                label,
                false,
                move |window, cx| {
                    let row = rows.get(selected_ix).map(|item| &item.row);
                    run(active_section, row, window, cx);
                },
                cx,
            ));
        }
        if let Some((label, run)) = &self.screen.primary {
            let run = run.clone();
            let chord = if mac { "⌘↵" } else { "Ctrl+Enter" };
            chips.push(footer_chip(
                SharedString::from(format!("{id}.key.primary")),
                chord.into(),
                label,
                false,
                move |window, cx| run(window, cx),
                cx,
            ));
        }

        let footer = div()
            .id(SharedString::from(format!("{id}.footer")))
            .test_support()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(space::SM)
            .px(space::XL)
            .py(space::SM)
            .border_t_1()
            .border_color(t.line)
            .children(chips);

        div()
            .id(id)
            .test_support()
            .role(Role::Dialog)
            .aria_label(self.screen.title.clone())
            .key_context(self.context_str())
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.move_by(1, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.move_by(-1, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &Enter, window, cx| {
                this.run_open(this.selected, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, pick: &Pick, window, cx| {
                this.run_open(pick.0, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &QuickLook, window, cx| {
                this.run_peek(window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &Drill, window, cx| {
                this.run_drill(window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &DrillKey, window, cx| {
                if !this.run_screen_key("l", window, cx) && !this.run_drill(window, cx) {
                    this.start_filter(Some("l".into()), window, cx);
                }
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|_, _: &Back, window, cx| {
                overlay::back(window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &NextSection, _, cx| {
                this.step_section(1, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &PrevSection, _, cx| {
                this.step_section(-1, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &StartFilter, window, cx| {
                this.start_filter(None, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &OpenTab, window, cx| {
                if let Some((_, run)) = &this.screen.open_tab {
                    let run = run.clone();
                    let rows = this.current_rows(cx);
                    let row = rows
                        .get(this.selected.min(rows.len().saturating_sub(1)))
                        .map(|item| &item.row);
                    run(this.section, row, window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &Primary, window, cx| {
                if let Some((_, run)) = &this.screen.primary {
                    let run = run.clone();
                    run(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &RowMenu, window, cx| {
                this.run_row_menu(window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &InputMoveDown, window, cx| {
                if this.filter_focused(window, cx) {
                    this.move_by(1, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &InputMoveUp, window, cx| {
                if this.filter_focused(window, cx) {
                    this.move_by(-1, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &InputEnter, window, cx| {
                if this.filter_focused(window, cx) {
                    this.run_open(this.selected, window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &InputMoveRight, window, cx| {
                if this.filter_focused(window, cx) {
                    let f = this.filter.read(cx);
                    if f.cursor() >= f.value().len() {
                        this.run_drill(window, cx);
                        cx.stop_propagation();
                    }
                }
            }))
            .capture_action(cx.listener(|this, _: &InputMoveLeft, window, cx| {
                if this.filter_focused(window, cx) && this.filter.read(cx).cursor() == 0 {
                    overlay::back(window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "backspace"
                    && !e.keystroke.modifiers.modified()
                    && this.filter_focused(window, cx)
                    && this.filter.read(cx).value().is_empty()
                {
                    if this.list_mode() {
                        window.focus(&this.list_focus, cx);
                    } else {
                        overlay::back(window, cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let in_input = window.context_stack().iter().any(|c| c.contains("Input"));
                if in_input
                    || overlay::of(window, cx)
                        .is_some_and(|o| o.read(cx).matches_trigger(&e.keystroke, cx))
                {
                    return;
                }
                if !e.keystroke.modifiers.modified()
                    && this.run_screen_key(&e.keystroke.key, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if let Some(ch) = printable_char(&e.keystroke) {
                    this.start_filter(Some(ch), window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(header)
            .child(body)
            .child(footer)
    }
}

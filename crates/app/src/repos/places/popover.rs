//! The Places popover view: filter input, list rows and keyboard footer.

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{
    Enter as InputEnter, InputEvent, InputState, MoveDown as InputMoveDown,
    MoveRight as InputMoveRight, MoveUp as InputMoveUp,
};
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, Role,
    ScrollHandle, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use kernel::remote::devices;
use kernel::settings::Settings;
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::menu;
use ui::overlay;
use ui::theme::{control, mono, rail, segment};
use ui::{self, Icon, highlighted, space, text, theme};

use super::entries::{Entry, MenuFn, PlacesRow, build_entries};
use super::{Hosts, SCREEN_ID, remote};
use crate::actions;

pub(super) struct PlacesPopover {
    filter: Entity<InputState>,
    selected: usize,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl PlacesPopover {
    pub(super) fn new(initial_query: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder("Filter machines, workspaces…");
            if initial_query.is_empty() {
                input
            } else {
                input.default_value(initial_query.clone())
            }
        });
        if !initial_query.is_empty() {
            let end = initial_query.len();
            filter.update(cx, |f, cx| f.set_selected_range(end..end, cx));
        }
        let sub = cx.subscribe_in(&filter, window, |this, _, e: &InputEvent, _, cx| {
            if matches!(e, InputEvent::Change) {
                this.selected = 0;
                this.scroll.scroll_to_item(0);
                cx.notify();
            }
        });
        let hosts = Hosts::global(cx);
        let forwards = remote::ports::Forwards::global(cx);
        let settings = Settings::global(cx);
        let workspace = Workspace::global(cx);
        let waiting = Waiting::global(cx);
        let me = cx.weak_entity();
        let dev_sub = devices::observe(cx, move |cx| {
            let _ = me.update(cx, |_, cx| cx.notify());
        });
        let subs = vec![
            sub,
            cx.observe(&hosts, |_, _, cx| cx.notify()),
            cx.observe(&forwards, |_, _, cx| cx.notify()),
            cx.observe(&settings, |_, _, cx| cx.notify()),
            cx.observe(&workspace, |_, _, cx| cx.notify()),
            cx.observe(&waiting, |_, _, cx| cx.notify()),
            dev_sub,
        ];
        let mut this = Self {
            filter,
            selected: 0,
            scroll: ScrollHandle::new(),
            _subs: subs,
        };
        if initial_query.is_empty() {
            let (entries, _) = build_entries("", cx);
            if let Some((entry_ix, row_ix)) = entries.iter().enumerate().find_map(|(ei, e)| match e
            {
                Entry::Item(r) if r.current => Some((ei, r.row_ix)),
                _ => None,
            }) {
                this.selected = row_ix;
                this.scroll.scroll_to_item(entry_ix);
            }
        }
        this
    }

    pub(super) fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.filter.read(cx).focus_handle(cx)
    }

    fn query(&self, cx: &App) -> String {
        self.filter.read(cx).value().to_string()
    }

    fn move_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self.query(cx);
        let (entries, count) = build_entries(&query, cx);
        if count == 0 {
            return;
        }
        let cur = self.selected.min(count - 1);
        let next = if delta < 0 {
            cur.saturating_sub(delta.unsigned_abs())
        } else {
            (cur + delta as usize).min(count - 1)
        };
        self.selected = next;
        if let Some(entry_ix) = entries
            .iter()
            .position(|e| matches!(e, Entry::Item(r) if r.row_ix == next))
        {
            self.scroll.scroll_to_item(entry_ix);
        }
        cx.notify();
    }

    fn row_at(&self, index: usize, cx: &App) -> Option<(usize, PlacesRow)> {
        let query = self.query(cx);
        let (entries, _) = build_entries(&query, cx);
        entries.into_iter().enumerate().find_map(|(ei, e)| match e {
            Entry::Item(r) if r.row_ix == index => Some((ei, r)),
            _ => None,
        })
    }

    fn selected_row(&self, cx: &App) -> Option<(usize, PlacesRow)> {
        let query = self.query(cx);
        let (entries, count) = build_entries(&query, cx);
        if count == 0 {
            return None;
        }
        let want = self.selected.min(count - 1);
        entries.into_iter().enumerate().find_map(|(ei, e)| match e {
            Entry::Item(r) if r.row_ix == want => Some((ei, r)),
            _ => None,
        })
    }

    fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, row)) = self.selected_row(cx) {
            (row.open)(window, cx);
        }
    }

    fn activate_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, row)) = self.row_at(index, cx) {
            self.selected = index;
            (row.open)(window, cx);
        }
    }

    fn drill(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some((_, row)) = self.selected_row(cx)
            && let Some(drill) = row.drill
        {
            drill(window, cx);
            return true;
        }
        false
    }

    fn rename_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some((_, row)) = self.selected_row(cx)
            && let Some(rename) = row.rename
        {
            rename(window, cx);
            return true;
        }
        false
    }

    fn open_row_menu(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((entry_ix, row)) = self.selected_row(cx)
            && let Some(build) = row.menu
        {
            let at = menu::scroll_anchor(&self.scroll, entry_ix);
            build(cx).show(at, window, cx);
        }
    }
}

fn hint_chip(
    id: &'static str,
    key_label: &'static str,
    label: &'static str,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    ui::quiet_button(id, "", cx)
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .h(segment::height())
        .px(space::XS)
        .gap(space::XS)
        .on_hint_click(move |_, window, cx| on_click(window, cx))
        .child(ui::kbd(key_label, cx))
        .child(
            div()
                .text_size(text::label())
                .text_color(t.muted)
                .child(label),
        )
        .into_any_element()
}

fn more_button(
    id: impl Into<gpui_kit::ElementId>,
    label: String,
    menu_fn: MenuFn,
    fallback_scroll: ScrollHandle,
    fallback_index: usize,
    cx: &App,
) -> AnyElement {
    ui::titled(
        ui::icon_button(id, Icon::More.size(control::SMALL_ICON), cx)
            .h(segment::height())
            .min_w(segment::height())
            .px(space::XS),
        label,
    )
    .test_support()
    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    .on_hint_click(move |e: &ClickEvent, window, cx| {
        cx.stop_propagation();
        let at = if e.is_keyboard() {
            menu::scroll_anchor(&fallback_scroll, fallback_index)
        } else {
            e.position()
        };
        menu_fn(cx).show(at, window, cx);
    })
    .into_any_element()
}

impl Render for PlacesPopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let query = self.query(cx);
        let (entries, count) = build_entries(&query, cx);
        if count == 0 {
            self.selected = 0;
        } else if self.selected >= count {
            self.selected = count - 1;
        }
        let selected_ix = self.selected;
        let selected_can_drill = entries
            .iter()
            .any(|e| matches!(e, Entry::Item(r) if r.row_ix == selected_ix && r.drill.is_some()));
        let filter_focused = self.filter.read(cx).focus_handle(cx).is_focused(window);

        let filter_bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::SM)
            .px(space::MD)
            .py(space::SM)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex_none()
                    .text_color(t.muted)
                    .child(Icon::Search.size(control::ICON)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(
                        ui::input(&self.filter, cx)
                            .id("places.filter")
                            .aria_label("Filter places"),
                    )
                    .child(ui::anchor("places.filter")),
            );

        let list_body: AnyElement = if count == 0 {
            div()
                .px(space::LG)
                .py(space::XL)
                .child(ui::placeholder(format!("No matches for \"{query}\"."), cx))
                .into_any_element()
        } else {
            let scroll = self.scroll.clone();
            let children: Vec<AnyElement> = entries
                .into_iter()
                .enumerate()
                .map(|(entry_ix, entry)| match entry {
                    Entry::Divider => div()
                        .flex_none()
                        .h(space::XXS)
                        .my(space::XS)
                        .mx(space::MD)
                        .border_t_1()
                        .border_color(t.line)
                        .into_any_element(),
                    Entry::GroupHeader { id, title } => div()
                        .id(id)
                        .test_support()
                        .flex()
                        .flex_none()
                        .items_center()
                        .px(space::MD)
                        .pt(space::SM)
                        .pb(space::XXS)
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child(title)
                        .into_any_element(),
                    Entry::MachineHeader {
                        id,
                        more_id,
                        name,
                        signal,
                        status,
                        tooltip,
                        aria_desc,
                        menu: menu_fn,
                    } => {
                        let more_label = format!("Actions for {name}");
                        let mut header = div()
                            .id(id)
                            .test_support()
                            .aria_label(name.clone())
                            .when_some(aria_desc, |d, desc| d.aria_description(desc))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_between()
                            .gap(space::SM)
                            .px(space::MD)
                            .pt(space::SM)
                            .pb(space::XXS)
                            .when_some(tooltip, |d, tip| d.tooltip(ui::tooltip::for_text(tip)))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(space::SM)
                                    .children(signal.map(|s| ui::signal_dot(s, cx)))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(text::label())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.muted)
                                            .child(name),
                                    )
                                    .when_some(status, |d, s| {
                                        d.child(
                                            div()
                                                .flex_none()
                                                .font_family(mono(cx))
                                                .text_size(text::label())
                                                .text_color(t.muted)
                                                .child(s),
                                        )
                                    }),
                            )
                            .child(more_button(
                                more_id,
                                more_label,
                                menu_fn.clone(),
                                scroll.clone(),
                                entry_ix,
                                cx,
                            ));
                        header = header.on_aux_click(move |e, w, cx| {
                            if e.is_secondary() {
                                menu_fn(cx).show(e.position(), w, cx);
                            }
                        });
                        header.into_any_element()
                    }
                    Entry::Item(row) => {
                        let ix = row.row_ix;
                        let sel = ix == selected_ix;
                        let dimmed = row.dimmed;
                        let fg = if dimmed { t.muted } else { t.fg };
                        let label_el = div()
                            .min_w_0()
                            .truncate()
                            .text_size(text::body())
                            .font_weight(if row.current {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(fg)
                            .child(if row.indices.is_empty() {
                                row.label.clone().into_any_element()
                            } else {
                                highlighted(row.label.clone(), &row.indices, cx).into_any_element()
                            });
                        let leading = div()
                            .flex()
                            .flex_none()
                            .w(control::ICON)
                            .items_center()
                            .justify_center()
                            .children(if let Some(sig) = row.signal {
                                Some(ui::signal_dot(sig, cx).into_any_element())
                            } else if row.current {
                                Some(
                                    div()
                                        .text_color(t.fg)
                                        .child(Icon::Check.size(control::SMALL_ICON))
                                        .into_any_element(),
                                )
                            } else {
                                row.icon.map(|ic| {
                                    div()
                                        .text_color(t.muted)
                                        .child(ic.size(control::SMALL_ICON))
                                        .into_any_element()
                                })
                            });

                        let open_fn = row.open;
                        let drill_fn = row.drill;
                        let menu_fn = row.menu;
                        let more_el = menu_fn.as_ref().map(|mf| {
                            more_button(
                                ("places.more", ix),
                                format!("Actions for {}", row.label),
                                mf.clone(),
                                scroll.clone(),
                                entry_ix,
                                cx,
                            )
                        });
                        let chevron_el = drill_fn.map(|df| {
                            ui::titled(
                                ui::icon_button(
                                    ("places.drill", ix),
                                    Icon::Chevron.size(control::CHEVRON),
                                    cx,
                                )
                                .h(segment::height())
                                .min_w(segment::height())
                                .px(space::XXS),
                                format!("Sessions in {}", row.label),
                            )
                            .test_support()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_hint_click(move |_, w, cx| {
                                cx.stop_propagation();
                                df(w, cx);
                            })
                        });

                        ui::list_row(("places.row", ix), sel, filter_focused, cx)
                            .role(Role::ListItem)
                            .aria_label(row.label)
                            .when_some(row.aria_desc, |el, d| el.aria_description(d))
                            .aria_selected(sel)
                            .when(row.current, |el| el.aria_toggled(true.into()))
                            .test_support()
                            .h(rail::row())
                            .mx(space::XS)
                            .px(space::SM)
                            .when(dimmed, |el| el.opacity(0.55))
                            .on_hint_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.selected = ix;
                                open_fn(window, cx);
                            }))
                            .when_some(menu_fn, |el, mf| {
                                el.on_aux_click(move |e, w, cx| {
                                    if e.is_secondary() {
                                        mf(cx).show(e.position(), w, cx);
                                    }
                                })
                            })
                            .child(leading)
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(space::SM)
                                    .overflow_hidden()
                                    .child(label_el)
                                    .when_some(row.detail, |d, detail| {
                                        d.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(text::label())
                                                .text_color(t.muted)
                                                .child(detail),
                                        )
                                    }),
                            )
                            .children(more_el)
                            .children(chevron_el)
                            .into_any_element()
                    }
                })
                .collect();

            div()
                .id("places.list")
                .test_support()
                .flex()
                .flex_1()
                .flex_col()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .py(space::XS)
                .children(children)
                .into_any_element()
        };

        let me_enter = cx.weak_entity();
        let me_drill = cx.weak_entity();
        let mut hints = Vec::with_capacity(3);
        if count > 0 {
            hints.push(hint_chip(
                "places.key.enter",
                "↵",
                "Switch",
                move |window, cx| {
                    let _ = me_enter.update(cx, |v, cx| v.activate(window, cx));
                },
                cx,
            ));
        }
        if selected_can_drill {
            hints.push(hint_chip(
                "places.key.drill",
                "→",
                "Sessions",
                move |window, cx| {
                    let _ = me_drill.update(cx, |v, cx| {
                        v.drill(window, cx);
                    });
                },
                cx,
            ));
        }
        hints.push(hint_chip(
            "places.key.esc",
            "Esc",
            "Close",
            overlay::close,
            cx,
        ));

        let footer = div()
            .id("places.footer")
            .test_support()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::MD)
            .px(space::MD)
            .py(space::XS)
            .border_t_1()
            .border_color(t.line)
            .children(hints)
            .child(ui::anchor("places.footer"));

        div()
            .id(SCREEN_ID)
            .key_context("Places")
            .test_support()
            .role(Role::Dialog)
            .aria_label("Places")
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .capture_action(cx.listener(|this, jump: &actions::JumpRecent, window, cx| {
                this.activate_at(jump.0, window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &InputMoveDown, _, cx| {
                this.move_by(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &InputMoveUp, _, cx| {
                this.move_by(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &InputEnter, window, cx| {
                this.activate(window, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &InputMoveRight, window, cx| {
                let f = this.filter.read(cx);
                if f.cursor() >= f.value().len() && this.drill(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let m = &e.keystroke.modifiers;
                if m.control && !m.platform && !m.alt && !m.shift {
                    match e.keystroke.key.as_str() {
                        "n" => {
                            this.move_by(1, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                            return;
                        }
                        "p" => {
                            this.move_by(-1, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                            return;
                        }
                        _ => {}
                    }
                }
                if !m.modified() && e.keystroke.key == "f2" && this.rename_selected(window, cx) {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if menu::is_trigger(e) {
                    this.open_row_menu(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .child(filter_bar)
            .child(list_body)
            .child(footer)
    }
}

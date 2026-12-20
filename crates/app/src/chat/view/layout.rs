use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, Context, Div, ExternalPaths, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, Role, Stateful, StatefulInteractiveElement, Styled, Window,
    canvas, div, list, prelude::FluentBuilder, px, relative,
};
use kernel::doc::Location;
use ui::key_hints::HintClick;
use ui::theme::chat as size;
use ui::{self, radius, space, theme};

use super::ChatView;
use super::transcript::Transcript;
use crate::files::{self, DragFile};

impl ChatView {
    pub(super) fn transcript_pane(
        &self,
        transcript: Rc<Transcript>,
        inset: Pixels,
        cx: &mut Context<Self>,
    ) -> ObservedElement<Stateful<Div>> {
        let row_count = transcript.rows.len();
        let empty = (row_count == 0).then(|| self.empty(cx));
        let working = self.working_overlay(cx);
        let working_clearance = working.is_some();
        let clearance = if working_clearance {
            size::status() + space::MD
        } else {
            Pixels::ZERO
        };
        let list_h = self.list.viewport_bounds().size.height;
        let ask_pane_h = if list_h > Pixels::ZERO {
            (list_h - clearance).max(Pixels::ZERO)
        } else if self.transcript_height > Pixels::ZERO {
            (self.transcript_height - size::PAD - size::GAP - clearance).max(Pixels::ZERO)
        } else {
            Pixels::ZERO
        };
        let me = self.me.clone();
        let rows = list(self.list.clone(), move |ix, window, cx| {
            let row = transcript.rows.get(ix).cloned();
            let el = row.zip(me.upgrade()).map(|(row, me)| {
                me.update(cx, |v, cx| {
                    v.transcript_row(row, &transcript.items, ask_pane_h, window, cx)
                })
            });
            div()
                .w_full()
                .flex()
                .justify_center()
                .px(inset)
                .when(working_clearance && ix + 1 == row_count, |d| {
                    d.pb(size::status() + space::MD)
                })
                .child(
                    div()
                        .w_full()
                        .max_w(size::CONVERSATION)
                        .min_w_0()
                        .children(el),
                )
                .into_any_element()
        });
        let overlays = self.transcript_overlays(working, empty.is_none(), inset, cx);
        let me_transcript = self.me.clone();
        let measure_transcript = canvas(
            move |bounds, _, cx| {
                let h = bounds.size.height;
                me_transcript
                    .update(cx, |this, cx| {
                        if (this.transcript_height - h).abs() > px(0.5) {
                            this.transcript_height = h;
                            cx.notify();
                        }
                    })
                    .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .id("chat.items")
            .test_support()
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .flex_1()
            .min_h_0()
            .pt(size::PAD)
            .pb(size::GAP)
            .child(measure_transcript)
            .map(|d| match empty {
                Some(empty) => d.px(inset).overflow_y_scroll().child(div().flex_1()).child(
                    div()
                        .flex_none()
                        .w_full()
                        .max_w(size::CONVERSATION)
                        .min_w_0()
                        .when(working_clearance, |d| d.pb(size::status() + space::MD))
                        .child(empty),
                ),
                None => d.child(rows.size_full()),
            })
            .children(overlays)
    }

    fn transcript_overlays(
        &self,
        working: Option<AnyElement>,
        has_rows: bool,
        inset: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let latest = (!self.stick && has_rows).then(|| self.latest_pill(cx));
        let removed = self.queue_removed_toasts(cx);
        let bottom_row = match (working, latest) {
            (Some(working), Some(latest)) => Some(
                div()
                    .w_full()
                    .max_w(size::CONVERSATION)
                    .min_w_0()
                    .flex()
                    .items_end()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .child(working),
                    )
                    .child(latest.flex_none())
                    .child(div().flex_1().min_w_0()),
            ),
            (Some(working), None) => Some(
                div()
                    .w_full()
                    .max_w(size::CONVERSATION)
                    .min_w_0()
                    .flex()
                    .items_center()
                    .child(working),
            ),
            (None, Some(latest)) => Some(
                div()
                    .w_full()
                    .max_w(size::CONVERSATION)
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(latest),
            ),
            (None, None) => None,
        };
        (bottom_row.is_some() || removed.is_some()).then(|| {
            div()
                .absolute()
                .bottom(space::MD)
                .left_0()
                .right_0()
                .px(inset)
                .flex()
                .flex_col()
                .items_center()
                .gap(space::XS)
                .children(bottom_row)
                .children(removed)
        })
    }

    fn latest_pill(&self, cx: &mut Context<Self>) -> ObservedElement<Stateful<Div>> {
        let t = theme(cx);
        let label = if self.session.read(cx).busy(cx) {
            "↓ Streaming…"
        } else {
            "↓ Latest"
        };
        ui::pill("chat.latest", label)
            .test_support()
            .role(Role::Button)
            .aria_label(label)
            .min_w(size::latest_min())
            .justify_center()
            .bg(t.popover_bg)
            .border_color(t.panel_edge)
            .text_color(t.fg)
            .shadow(t.shadow.clone())
            .hover(|s| s.bg(t.popover_bg.blend(t.hover)))
            .on_hint_click(cx.listener(|this, _, _, cx| {
                this.stick = true;
                this.list.scroll_to_end();
                cx.notify();
            }))
    }

    fn composer_stack(
        &self,
        panel_h: Pixels,
        has_chips: bool,
        cx: &mut Context<Self>,
    ) -> (Option<Stateful<Div>>, Pixels) {
        let has_review = self.session.read(cx).review.is_some();
        let footer = self.footer(cx);
        let suggestions = self.suggestions(cx);
        let queue_rows = self.queue_rows(cx);
        let only_review =
            has_review && footer.is_none() && suggestions.is_none() && queue_rows.is_none();
        let has_stack =
            has_review || footer.is_some() || suggestions.is_some() || queue_rows.is_some();
        let review_cap = panel_h * 0.25;
        let stack_cap = if only_review {
            review_cap
        } else if has_chips {
            panel_h * 0.36
        } else {
            panel_h * 0.45
        };
        let chips_cap = if has_stack {
            panel_h * 0.09
        } else {
            panel_h * 0.22
        };
        let review = self.review(review_cap.min(stack_cap), only_review, cx);
        let stack = has_stack.then(|| {
            div()
                .id("chat.composer.stack")
                .flex()
                .flex_1()
                .flex_col()
                .min_h_0()
                .max_h(stack_cap)
                .map(|d| match only_review {
                    true => d.overflow_hidden(),
                    false => d.overflow_y_scroll(),
                })
                .gap(size::PAD)
                .children(review)
                .children(footer)
                .children(suggestions)
                .children(queue_rows)
        });
        (stack, chips_cap)
    }

    pub(super) fn composer_section(
        &mut self,
        panel_h: Pixels,
        inset: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let chips = self.chips(window, cx);
        let (stack, chips_cap) = self.composer_stack(panel_h, chips.is_some(), cx);
        let chips = chips.map(|chips| {
            div()
                .id("chat.composer.chips")
                .flex_none()
                .min_h_0()
                .max_h(chips_cap)
                .overflow_y_scroll()
                .child(chips)
        });
        if !self.session.read(cx).is_new(cx) {
            self.menu = None;
        }
        let card = self.composer_card(chips, window, cx);
        div()
            .flex()
            .justify_center()
            .flex_none()
            .min_h_0()
            .max_h(relative(0.88))
            .overflow_hidden()
            .px(inset)
            .pt(size::PAD)
            .pb(ui::GAP)
            .child(
                div()
                    .id("chat.input")
                    .test_support()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .w_full()
                    .max_w(size::CONVERSATION)
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .gap(size::PAD)
                    .children(stack)
                    .children(self.checkout_label(window, cx))
                    .child(card),
            )
    }

    fn composer_card(
        &self,
        chips: Option<Stateful<Div>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ObservedElement<Stateful<Div>> {
        let t = theme(cx);
        let bar = self.bar(window, cx);
        let me = self.me.clone();
        let measure = canvas(
            move |bounds, _, cx| {
                let w = bounds.size.width;
                me.update(cx, |this, cx| {
                    if (this.bar_width - w).abs() > px(0.5) {
                        this.bar_width = w;
                        cx.notify();
                    }
                })
                .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .id("chat.composer")
            .test_support()
            .relative()
            .flex_none()
            .child(ui::anchor("chat.composer"))
            .track_focus(&self.composer_focus)
            // A click beside the text puts the caret in it.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !window.default_prevented() {
                        window.prevent_default();
                        this.focus(window, cx);
                    }
                }),
            )
            .bg(t.header_bg)
            .rounded(radius::FIELD)
            .border_1()
            .border_color(match self.composer_focus.contains_focused(window, cx) {
                true => t.selected_ring,
                false => t.line,
            })
            .drag_over::<ExternalPaths>({
                let (ring, hover) = (t.selected_ring, t.hover);
                move |d, _, _, _| d.border_color(ring).bg(hover)
            })
            .on_drop(cx.listener(|this, p: &ExternalPaths, _, cx| {
                this.attach(p.paths().to_vec(), false, cx)
            }))
            .drag_over::<DragFile>({
                let (ring, hover) = (t.selected_ring, t.hover);
                move |d, _, _, _| d.border_color(ring).bg(hover)
            })
            .on_drop(
                cx.listener(|this, f: &DragFile, _, cx| this.attach(vec![f.0.clone()], true, cx)),
            )
            .flex()
            .flex_col()
            .p(size::PAD)
            .gap(size::GAP)
            .child(measure)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && this.menu.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .children(chips)
            .child(div().flex_none().child(self.textarea(cx)))
            .child(div().flex_none().child(bar))
    }
}

pub(in crate::chat::view) fn file_context_menu(loc: &Location, local: bool) -> ui::Menu {
    let abs = ui::menu::checkout_path(&loc.repo, &loc.path);
    let path = PathBuf::from(&abs);
    let mut menu = ui::Menu::default().item("Open", {
        let loc = loc.clone();
        move |_, cx| kernel::nav::open(cx, loc.clone())
    });
    if local {
        menu = menu.item(files::REVEAL_LABEL, files::reveal_menu_item(path));
    }
    menu.separator()
        .item("Copy Path", ui::menu::copy_path(&abs))
}

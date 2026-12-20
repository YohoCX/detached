//! Review page header with keyboard hints and the session queue rail.

use detached_core::sessions::Workset;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, relative,
};
use kernel::workset::acceptance;

use super::super::{data, readiness};
use super::{Review, status_text};
use crate::{keymap, util};
use ui::key_hints::HintClick;
use ui::theme::{mono, review};
use ui::{self, Signal, radius, space, text, theme};

impl Review {
    pub(super) fn queue_panel(
        &self,
        sets: &[Workset],
        narrow: bool,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if sets.len() <= 1 {
            return None;
        }
        let t = theme(cx);
        let at = sets
            .iter()
            .position(|s| Some(&s.id) == self.selected.as_ref())
            .map_or(0, |i| i + 1);
        let items: Vec<_> = sets
            .iter()
            .enumerate()
            .map(|(i, set)| self.queue_item(i, set, narrow, cx))
            .collect();
        let queue_head = format!("Queue · {at} of {}", sets.len());
        Some(
            div()
                .id("review.queue")
                .test_support()
                .flex()
                .flex_col()
                .flex_none()
                .when(!narrow, |d| d.w(review::QUEUE).overflow_y_scroll())
                .when(narrow, |d| d.w_full())
                .p(space::SM)
                .gap(space::XS)
                .rounded(radius::PANEL)
                .bg(t.card)
                .child(
                    div()
                        .id("review.queue.header")
                        .test_support()
                        .aria_label(queue_head.clone())
                        .flex()
                        .items_center()
                        .px(space::MD)
                        .py(space::XS)
                        .text_size(text::small())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(queue_head),
                )
                .child(
                    div()
                        .id("review.queue.items")
                        .flex()
                        .gap(space::XS)
                        .min_w_0()
                        .when(narrow, |d| d.overflow_x_scroll())
                        .when(!narrow, |d| d.flex_col())
                        .children(items),
                ),
        )
    }

    fn queue_item(
        &self,
        i: usize,
        set: &Workset,
        narrow: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let selected = self.selected.as_ref() == Some(&set.id);
        let meta = data::session_signal(cx, Some(set));
        let status = status_text(&meta);
        let overlap = self
            .overlaps
            .get(&set.id)
            .and_then(|o| o.loaded(cx))
            .and_then(|o| o.value.as_ref())
            .and_then(|o| o.iter().flat_map(|o| &o.paths).next())
            .map(|path| format!("Overlap: {}", util::folder_name(path)));
        let name = SharedString::from(set.name.clone());
        let id = set.id.clone();
        let merge_summary = acceptance::loaded_preview(cx, set).map(readiness::summary);
        let mut tip_parts = vec![set.name.clone()];
        if !meta.sub_left.is_empty() {
            tip_parts.push(meta.sub_left.clone());
        }
        if let Some(o) = &overlap {
            tip_parts.push(o.clone());
        }
        if let Some(s) = &merge_summary {
            tip_parts.push(s.clone());
        }
        let tip = tip_parts.join("\n");
        let subline = queue_item_subline(i, meta.sub_left, merge_summary, overlap, cx);
        ui::row(("review.session", i), selected, cx)
            .test_support()
            .aria_label(name.clone())
            .aria_description(tip.clone())
            .aria_selected(selected)
            .flex_col()
            .items_start()
            .overflow_hidden()
            .gap(space::XS)
            .px(space::MD)
            .py(space::SM)
            .when(narrow, |r| r.flex_none().w(review::QUEUE))
            .when(!narrow, |r| r.w_full())
            .when(selected, |r| r.bg(t.selected))
            .tooltip(ui::tooltip::for_text(tip))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .child(ui::signal_dot(meta.signal, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(name),
                    )
                    .child(
                        ui::signal_pill(
                            ("review.status", i),
                            meta.sub_right_signal.unwrap_or(Signal::Neutral),
                            status.clone(),
                            cx,
                        )
                        .test_support()
                        .aria_label(status),
                    ),
            )
            .children(subline)
            .on_hint_click(cx.listener(move |this, _, _, cx| this.select(Some(id.clone()), cx)))
    }
}

fn queue_item_subline(
    i: usize,
    sub_left: String,
    merge_summary: Option<String>,
    overlap: Option<String>,
    cx: &App,
) -> Option<Div> {
    let has_overlap = overlap.is_some();
    let has_summary = merge_summary.is_some();
    let has_sub_left = !sub_left.is_empty();
    if !(has_sub_left || has_overlap || has_summary) {
        return None;
    }
    let t = theme(cx);
    Some(
        div()
            .flex()
            .items_center()
            .gap(space::XS)
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .when(has_sub_left, |d| {
                d.child(
                    div()
                        .min_w_0()
                        .when(has_summary && has_overlap, |s| s.max_w(relative(0.35)))
                        .when(has_summary ^ has_overlap, |s| s.max_w(relative(0.5)))
                        .truncate()
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(sub_left),
                )
            })
            .when_some(merge_summary, |d, summary| {
                d.when(has_sub_left, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child("·"),
                    )
                })
                .child(
                    div()
                        .id(("review.availability", i))
                        .test_support()
                        .aria_label(summary.clone())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(summary),
                )
            })
            .when_some(overlap, |d, overlap| {
                d.child(
                    ui::signal_pill(("review.overlap", i), Signal::Wait, overlap.clone(), cx)
                        .test_support()
                        .aria_label(SharedString::from(overlap))
                        .when(has_summary, |p| p.max_w(relative(0.4)))
                        .when(!has_summary && has_sub_left, |p| p.max_w(relative(0.5))),
                )
            }),
    )
}

pub(super) fn header(show_queue: bool, has_sets: bool, cx: &App) -> Div {
    let t = theme(cx);
    let hints = [
        ("review.rework", "Rework notes"),
        ("review.skip", "Move to end"),
        ("review.next", "Queue"),
    ]
    .into_iter()
    .filter(|(id, _)| (*id != "review.skip" && *id != "review.next") || show_queue)
    .filter(|(id, _)| *id != "review.rework" || has_sets)
    .map(|(id, label)| {
        let mut keys = vec![keymap::chord_for(id, cx)];
        if id == "review.next" {
            keys.push(keymap::chord_for("review.prev", cx));
        }
        div()
            .id(SharedString::from(format!("review.hint.{id}")))
            .test_support()
            .aria_label(label)
            .flex()
            .items_center()
            .gap(space::XS)
            .children(
                keys.into_iter()
                    .filter(|k| !k.is_empty())
                    .map(|k| ui::kbd(k, cx)),
            )
            .child(label)
    });

    div()
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(space::LG)
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(text::body())
                .child("Review"),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space::LG)
                .children(hints.map(|h| h.text_size(text::small()).text_color(t.muted))),
        )
}

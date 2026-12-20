use detached_core::sessions::mission::Brief;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, Div, FontWeight, InteractiveElement, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use ui::theme::chat as size;
use ui::{space, text, theme};

use super::super::ChatView;
use super::super::format::{MissionItem, mission_layout};

impl ChatView {
    pub(super) fn ask_mission_block(
        &self,
        (i, id): (usize, &str),
        brief: &Brief,
        input_max_h: Pixels,
        cx: &App,
    ) -> Div {
        let expanded = self.expanded_asks.contains(id);
        let layout = mission_layout(brief);
        let toggle = (!layout.secondary.is_empty()).then(|| {
            self.ask_more_button(
                (i, id),
                if expanded { "Show less" } else { "Show more" }.into(),
                expanded,
                cx,
            )
        });
        let mut aria_parts: Vec<String> = layout
            .primary
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect();
        for w in &layout.workers {
            aria_parts.push(format!("Worker: {}", w.label));
        }
        for p in &layout.loops {
            aria_parts.push(format!("Plan loop: {}", p.label));
        }
        if expanded {
            for (k, v) in &layout.secondary {
                aria_parts.push(format!("{k}: {v}"));
            }
        }
        let aria = aria_parts.join("\n");
        let workers_label = if layout.workers.len() == 1 {
            "Worker"
        } else {
            "Workers"
        };
        let loops_label = if layout.loops.len() == 1 {
            "Plan loop"
        } else {
            "Plan loops"
        };
        let primary_rows = layout.primary.into_iter().map(|kv| mission_kv(kv, cx));
        let workers_row =
            mission_item_group(i, "chat.ask.worker", workers_label, layout.workers, cx);
        let loops_row = mission_item_group(i, "chat.ask.loop", loops_label, layout.loops, cx);
        let secondary_rows = if expanded {
            layout
                .secondary
                .into_iter()
                .map(|kv| mission_kv(kv, cx))
                .collect()
        } else {
            Vec::new()
        };
        div()
            .flex()
            .flex_col()
            .gap(space::XS)
            .child(
                div()
                    .id(("chat.ask.input", i))
                    .test_support()
                    .aria_label(SharedString::from(aria))
                    .max_h(input_max_h)
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .children(primary_rows)
                    .children(workers_row)
                    .children(loops_row)
                    .children(secondary_rows),
            )
            .children(toggle)
    }
}

fn mission_kv((k, v): (String, String), cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex()
        .items_start()
        .gap(space::SM)
        .min_w_0()
        .child(
            div()
                .flex_none()
                .w(size::mission_key())
                .text_size(text::small())
                .text_color(t.muted)
                .font_weight(FontWeight::MEDIUM)
                .child(k),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(text::small())
                .whitespace_normal()
                .child(v),
        )
}

fn mission_item_group(
    i: usize,
    kind_id: &'static str,
    label: &'static str,
    items: Vec<MissionItem>,
    cx: &App,
) -> Option<Div> {
    let t = theme(cx);
    (!items.is_empty()).then(|| {
        div()
            .flex()
            .items_start()
            .gap(space::SM)
            .min_w_0()
            .child(
                div()
                    .flex_none()
                    .w(size::mission_key())
                    .text_size(text::small())
                    .text_color(t.muted)
                    .font_weight(FontWeight::MEDIUM)
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .gap(space::XXS)
                    .min_w_0()
                    .children(items.into_iter().enumerate().map(|(idx, item)| {
                        let row_id = SharedString::from(format!("{kind_id}.{i}.{idx}"));
                        let tip = item.tip.clone();
                        div()
                            .id(row_id)
                            .test_support()
                            .aria_label(SharedString::from(item.label.clone()))
                            .when_some(tip, |d, tip| {
                                let tt = tip.clone();
                                d.aria_description(SharedString::from(tip)).tooltip(
                                    move |window, cx| Tooltip::new(tt.clone()).build(window, cx),
                                )
                            })
                            .min_w_0()
                            .truncate()
                            .text_size(text::small())
                            .child(item.label)
                    })),
            )
    })
}
